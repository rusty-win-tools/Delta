use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use similar::{DiffTag, TextDiff};
use std::{fmt::Write, time::Duration};

pub const TEXT_LIMIT: usize = 4 << 20;
pub const HEX_LIMIT: usize = 64 << 10;
const MAX_LINES: usize = 100_000;

pub fn decode(bytes: &[u8]) -> Option<String> {
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let (words, tail) = bytes[2..].as_chunks::<2>();
        if !tail.is_empty() {
            return None;
        }
        let convert = if bytes[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        String::from_utf16(&words.iter().copied().map(convert).collect::<Vec<_>>()).ok()?
    } else {
        std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .ok()?
            .to_owned()
    };
    (!text.chars().any(|c| c.is_control() && !c.is_whitespace())).then_some(text)
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::new();
    for (index, chunk) in bytes[..bytes.len().min(HEX_LIMIT)].chunks(16).enumerate() {
        write!(output, "{:08X}  ", index * 16).unwrap();
        for byte in chunk {
            write!(output, "{byte:02X} ").unwrap();
        }
        output.push('\n');
    }
    output
}

fn split(raw: &str) -> (&str, &'static str) {
    if let Some(line) = raw.strip_suffix("\r\n") {
        (line, "CRLF")
    } else if let Some(line) = raw.strip_suffix('\n') {
        (line, "LF")
    } else {
        (raw, "EOF")
    }
}

struct Line {
    number: usize,
    text: String,
    emphasis: std::ops::Range<usize>,
}

struct Aligned {
    cells: [Option<Line>; 2],
    changed: bool,
}

impl Aligned {
    fn data(&self, column: usize, full: bool) -> Value {
        let cells = self.cells.each_ref().map(|cell| {
            cell.as_ref().map(|line| {
                if full {
                    return json!({"number":line.number,"text":line.text});
                }
                let start = line
                    .text
                    .char_indices()
                    .nth(column)
                    .map_or(line.text.len(), |(n, _)| n);
                let end = line
                    .text
                    .floor_char_boundary((start + 1024).min(line.text.len()));
                let first = line.emphasis.start.clamp(start, end);
                let last = line.emphasis.end.clamp(start, end);
                json!({"number":line.number,"text":&line.text[start..end],
                    "before":line.text[start..first].encode_utf16().count(),
                    "span":line.text[first..last].encode_utf16().count()})
            })
        });
        json!({"cells":cells,"changed":self.changed})
    }
}

pub struct TextView {
    label: String,
    rows: Vec<Aligned>,
    changes: Vec<usize>,
}

impl TextView {
    pub fn from_bytes(data: [&[u8]; 2], sizes: [u64; 2]) -> Result<Self> {
        if sizes.iter().all(|n| *n <= TEXT_LIMIT as u64)
            && let [Some(a), Some(b)] = data.map(decode)
            && let Ok(lines) = Self::new([a, b], "Text".into())
        {
            return Ok(lines);
        }
        let kind = if sizes.iter().any(|n| *n > HEX_LIMIT as u64) {
            "Hex · first 64 KiB only"
        } else {
            "Hex · byte offsets"
        };
        Self::new(data.map(hex), kind.into())
    }

    pub fn new(text: [String; 2], label: String) -> Result<Self> {
        let lines = text.each_ref().map(|text| {
            text.split_inclusive('\n')
                .take(MAX_LINES + 1)
                .collect::<Vec<_>>()
        });
        ensure!(
            lines.iter().all(|v| v.len() <= MAX_LINES),
            "Too many lines for a text preview."
        );
        let diff = TextDiff::configure()
            .timeout(Duration::from_secs(2))
            .diff_slices(&lines[0], &lines[1]);
        let mut changes = vec![];
        let mut rows: Vec<Aligned> = vec![];
        for op in diff.ops() {
            let (tag, left, right) = op.as_tag_tuple();
            let changed = tag != DiffTag::Equal;
            if changed && rows.last().is_none_or(|row| !row.changed) {
                changes.push(rows.len());
            }
            for offset in 0..left.len().max(right.len()) {
                let source = [&left, &right];
                let pair = [0, 1].map(|side| {
                    let index = source[side].start + offset;
                    (index < source[side].end).then(|| (index, split(lines[side][index])))
                });
                let show_ending = matches!(pair,[Some((_,(_,a))),Some((_,(_,b)))] if a!=b);
                let mut cells = pair.map(|cell| {
                    cell.map(|(index, (line, ending))| {
                        let mut text = line.replace('\t', "    ").replace('\r', "␍");
                        if show_ending {
                            write!(text, "  ‹{ending}›").unwrap();
                        }
                        Line {
                            number: index + 1,
                            emphasis: 0..text.len(),
                            text,
                        }
                    })
                });
                if changed && let [Some(a), Some(b)] = &mut cells {
                    let prefix = a
                        .text
                        .chars()
                        .zip(b.text.chars())
                        .take_while(|(a, b)| a == b)
                        .map(|(c, _)| c.len_utf8())
                        .sum::<usize>();
                    let suffix = a.text[prefix..]
                        .chars()
                        .rev()
                        .zip(b.text[prefix..].chars().rev())
                        .take_while(|(a, b)| a == b)
                        .map(|(c, _)| c.len_utf8())
                        .sum::<usize>();
                    a.emphasis = prefix..a.text.len() - suffix;
                    b.emphasis = prefix..b.text.len() - suffix;
                }
                rows.push(Aligned { cells, changed });
            }
        }
        Ok(Self {
            label,
            rows,
            changes,
        })
    }

    pub fn summary(&self, warning: Option<String>) -> Value {
        let columns = self
            .rows
            .iter()
            .flat_map(|row| row.cells.iter().flatten())
            .map(|line| line.text.chars().count())
            .max()
            .unwrap_or_default();
        json!({"running":false,"kind":"lines","label":self.label,"count":self.rows.len(),
            "changes":self.changes,"warning":warning,"columns":columns})
    }

    pub fn rows(&self, offset: usize, column: usize) -> Value {
        Value::Array(
            self.rows
                .iter()
                .skip(offset)
                .take(80)
                .map(|row| row.data(column, false))
                .collect(),
        )
    }

    pub fn line(&self, index: usize) -> Result<Value> {
        Ok(self
            .rows
            .get(index)
            .context("Choose a line.")?
            .data(0, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_paging_preserves_highlight_and_complete_unicode_line() -> Result<()> {
        let prefix = "日".repeat(1100);
        let left = format!("{prefix}🌍 end");
        let right = format!("{prefix}🌟 end");
        let view = TextView::new([left.clone(), right], "Text".into())?;
        let page = view.rows(0, 1099);
        assert_eq!(page[0]["cells"][0]["text"], "日🌍 end");
        assert_eq!(page[0]["cells"][0]["before"], 1);
        assert_eq!(page[0]["cells"][0]["span"], 2);
        assert_eq!(view.line(0)?["cells"][0]["text"], left);
        assert_eq!(view.rows(0, 1102)[0]["cells"][1]["span"], 0);
        Ok(())
    }

    #[test]
    fn aligns_inserts_and_preserves_unicode_and_line_endings() -> Result<()> {
        assert_eq!(decode(&[0xfe, 0xff, 0, 65]).as_deref(), Some("A"));
        let view = TextView::new(
            ["a\nb\nété\r\n".into(), "a\nnew\nb\nété".into()],
            "Text".into(),
        )?;
        assert_eq!(view.changes, [1, 3]);
        assert!(view.line(1)?["cells"][0].is_null());
        assert_eq!(view.line(3)?["cells"][0]["text"], "été  ‹CRLF›");
        assert_eq!(view.line(3)?["cells"][1]["text"], "été  ‹EOF›");
        Ok(())
    }
}
