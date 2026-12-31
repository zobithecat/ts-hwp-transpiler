//! Writing the file, and making sure that it says what it should.

use hwp_transpiler_core::ir::{IrDocument, IrError, Reader, Writer};
use serde::Serialize;

use super::{join, view, Node, Session};
use crate::export::markdown::{AssetMode, LlmOptions, MdOptions};
use crate::hwpx::section_writer::{write_section_xml, ShapeRefBounds};
use crate::hwpx::{HwpxReader, HwpxWriter};
use crate::import::markdown_llm::from_llm_markdown;

/// A finished file and what was found on opening it again.
pub struct Saved {
    pub bytes: Vec<u8>,
    pub check: Check,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    /// The file holds the edits and all else as it was.
    pub ok: bool,
    pub replaced: usize,
    pub inserted: usize,
    pub deleted: usize,
    pub rows_inserted: usize,
    pub rows_deleted: usize,
    /// Paragraphs with text that was given a colour.
    pub colored: usize,
    pub problems: Vec<Problem>,
    /// Differences the file would have without any edits, too: what the
    /// conversion does to this document. They don't count against `ok`.
    pub conversion: Vec<Problem>,
}

/// Records of the file that aren't as they should be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// `missing` from the file, or `extra` in it.
    pub kind: &'static str,
    pub record: String,
}

/// The file for a body, and how it differs from what it is made from
/// when read again.
struct Written {
    bytes: Vec<u8>,
    doc: IrDocument,
    read: IrDocument,
    problems: Vec<Problem>,
}

const MOST_PROBLEMS: usize = 50;

/// Where a record is, and what HWP and HWPX don't say in the same way.
const SKIPPED: [&str; 9] =
    ["id", "attr", "layout", "text_width", "height", "prop", "pad", "no_adjust", "level"];

impl Session {
    /// The document as HWPX, with the changed words in the colour it was
    /// opened with if they are to be `marked`.
    pub fn save(&self, marked: bool) -> Result<Saved, IrError> {
        // What wasn't edited stays as the source has it, unless that
        // doesn't come out right.
        if !self.source.is_empty() {
            let saved = self.save_as(marked, true)?;
            if saved.check.ok {
                return Ok(saved);
            }
        }
        self.save_as(marked, false)
    }

    fn save_as(&self, marked: bool, keep: bool) -> Result<Saved, IrError> {
        let mark = self.mark.as_ref().filter(|_| marked).map(|m| m.0);
        let Written { bytes, doc, read, mut problems } = self.write(&self.body(mark), keep)?;
        let mut conversion = Vec::new();
        if !problems.is_empty() {
            let mut before = self.write(&self.original, keep)?.problems;
            let same = |a: &Problem, b: &Problem| a.kind == b.kind && placeless(&a.record) == placeless(&b.record);
            problems.retain(|p| match before.iter().position(|b| same(b, p)) {
                Some(i) => {
                    conversion.push(before.swap_remove(i));
                    false
                }
                None => true,
            });
        }
        problems.extend(self.lost(&doc));
        problems.extend(self.uncolored(&read));
        let changes = self.changes();
        let count = |kind| changes.iter().filter(|c| c.kind == kind).count();
        problems.truncate(MOST_PROBLEMS);
        conversion.truncate(MOST_PROBLEMS);
        Ok(Saved {
            bytes,
            check: Check {
                ok: problems.is_empty(),
                replaced: count("replace"),
                inserted: count("insert"),
                deleted: count("delete"),
                rows_inserted: count("insert_row"),
                rows_deleted: count("delete_row"),
                colored: count("color"),
                problems,
                conversion,
            },
        })
    }

    fn write(&self, body: &str, keep: bool) -> Result<Written, IrError> {
        let mut doc = from_llm_markdown(&join(body, &self.assets))?;
        let expected = records(&mut doc);
        crate::hwpx::skeleton::bundle_default_skeleton(&mut doc);
        if keep {
            self.keep_source(&mut doc)?;
        }
        let bytes = HwpxWriter::default().write(&doc)?;
        let mut read = HwpxReader.read(&bytes)?;
        let mut problems = differences(&expected, &records(&mut read));
        let shapes = read.doc_info.char_shapes.len();
        let mut dangling = 0;
        for s in &read.sections {
            crate::inline_objects::walk(&s.paragraphs, &mut |p| {
                dangling += p.char_shape_runs.iter().filter(|r| r.char_shape_id as usize >= shapes).count();
            });
        }
        if dangling > 0 {
            let record = format!("{dangling} runs name a character shape the file doesn't have");
            problems.push(Problem { kind: "extra", record });
        }
        Ok(Written { bytes, doc, read, problems })
    }

    /// Give the sections the source's XML where the edits left it alone.
    /// A section that doesn't line up with the source is written anew.
    fn keep_source(&self, doc: &mut IrDocument) -> Result<(), IrError> {
        let base = from_llm_markdown(&join(&self.original, &self.assets))?;
        if doc.sections.len() != self.source.len() || base.sections.len() != self.source.len() {
            return Ok(());
        }
        let xml = |doc: &IrDocument, i: usize| {
            let bytes = write_section_xml(&doc.sections[i], &doc.bin_data, &ShapeRefBounds::from_doc(doc))?;
            String::from_utf8(bytes).map_err(|e| IrError::Invalid(e.to_string()))
        };
        for (i, source) in self.source.iter().enumerate() {
            let kept = super::keep::section(source, &xml(&base, i)?, &xml(doc, i)?);
            doc.sections[i].stream_bytes = kept.map(String::into_bytes);
        }
        Ok(())
    }

    /// Text of the session that didn't make it into the document.
    fn lost(&self, doc: &IrDocument) -> Vec<Problem> {
        let mut there = Vec::new();
        for s in &doc.sections {
            crate::inline_objects::walk(&s.paragraphs, &mut |p| there.push(p.text.replace('\u{FFFC}', "")));
        }
        let mut there: Vec<&str> = there.iter().map(String::as_str).filter(|t| !t.is_empty()).collect();
        there.sort_unstable();
        let mut here: Vec<String> = self
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Para(p) => Some(p.text.replace('\u{FFFC}', "")).filter(|t| !t.is_empty()),
                _ => None,
            })
            .collect();
        here.sort_unstable();
        let mut there = there.into_iter().peekable();
        let mut out = Vec::new();
        for text in &here {
            while there.peek().is_some_and(|t| *t < text.as_str()) {
                there.next();
            }
            if there.next_if(|t| t == text).is_none() {
                out.push(Problem { kind: "missing", record: view::plain(text) });
            }
        }
        out
    }
}

/// A record without what it says about rows: edits change that.
fn placeless(record: &str) -> String {
    let Some((name, rest)) = record.split_once('[').filter(|x| matches!(x.0, "TABLE" | "CELL")) else {
        return record.to_string();
    };
    let kept = |a: &&str| !["row=", "rows=", "rowspan="].iter().any(|k| a.starts_with(k));
    format!("{name}[{}", rest.split(',').filter(kept).collect::<Vec<_>>().join(","))
}

/// A document's records without what only says where they are.
fn records(doc: &mut IrDocument) -> Vec<String> {
    // Character shapes of nothing don't count. What an object has is
    // told with the object.
    let sections = doc.sections.clone();
    for s in &mut doc.sections {
        crate::inline_objects::walk_mut(&mut s.paragraphs, &mut |p| {
            let runs = &mut p.char_shape_runs;
            let len = p.text.encode_utf16().count() as u32;
            let starts: Vec<u32> = runs.iter().map(|r| r.start.min(len)).collect();
            let mut i = 0;
            runs.retain(|_| {
                i += 1;
                starts.get(i) != Some(&starts[i - 1])
            });
        });
    }
    let opts = MdOptions {
        llm: Some(LlmOptions::default()),
        asset_mode: AssetMode::Split,
        skip_section_bytes: true,
        page_markers: false,
        ..MdOptions::default()
    };
    let body = crate::export::markdown_llm::render_body(doc, &opts);
    doc.sections = sections;
    body.lines()
        .filter(|l| !l.is_empty() && !l.starts_with("<!--"))
        .map(|l| {
            let Some((name, rest)) = l.split_once('[') else { return l.to_string() };
            if name.starts_with("END ") {
                return name.to_string();
            }
            if name.contains(':') {
                return l.to_string();
            }
            let Some((attrs, text)) = rest.split_once(']') else { return l.to_string() };
            // The writer gives pictures ids of their own in it, and
            // spells out the font equations have anyway.
            let shell = |a: &str| name == "FIGURE" && a.starts_with("xml=");
            let kept = |a: &&str| {
                let key = a.split('=').next().unwrap_or("");
                !a.starts_with("par-") && !SKIPPED.contains(&key) && !shell(a) && *a != "font=HancomEQN"
            };
            let attrs: Vec<&str> = attrs.split(',').filter(kept).collect();
            format!("{name}[{}]{text}", attrs.join(","))
        })
        .collect()
}

fn differences(expected: &[String], got: &[String]) -> Vec<Problem> {
    let hash = |list: &[String]| -> Vec<u64> {
        use std::hash::{Hash, Hasher};
        list.iter()
            .map(|l| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                l.hash(&mut h);
                h.finish()
            })
            .collect()
    };
    let same = crate::line_layout::matches(&hash(expected), &hash(got));
    let (mut a, mut b) = (vec![false; expected.len()], vec![false; got.len()]);
    for (i, j) in same {
        (a[i], b[j]) = (true, true);
    }
    let left = |list: &[String], seen: &[bool], kind| {
        let records = list.iter().zip(seen).filter(|x| !x.1).map(|x| x.0.clone());
        records.map(|record| Problem { kind, record }).collect::<Vec<_>>()
    };
    let mut out = left(expected, &a, "missing");
    out.extend(left(got, &b, "extra"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_what_went_wrong() {
        let plan = include_bytes!("../../../../docs/examples/plan.hwpx");
        let mut good = HwpxReader.read(plan).unwrap();
        let s = Session::open(&good, None).unwrap();
        assert_eq!(s.lost(&good), []);
        let expected = records(&mut good);
        assert_eq!(differences(&expected, &records(&mut good)), []);

        // A paragraph gone, one with another shape, one cell in another place.
        let mut bad = good.clone();
        let gone = bad.sections[0].paragraphs.remove(5).text;
        bad.sections[0].paragraphs[3].header.para_shape_id += 1;
        let table = bad.sections[0].paragraphs.iter_mut().flat_map(|p| &mut p.controls).find_map(|c| {
            match &mut c.kind {
                hwp_transpiler_core::ir::ControlKind::Table(t) if t.cells.len() > 3 => Some(t),
                _ => None,
            }
        });
        table.unwrap().cells[3].col += 1;
        assert_eq!(s.lost(&bad), [Problem { kind: "missing", record: gone.clone() }]);
        let found = differences(&expected, &records(&mut bad));
        let kinds = |k| found.iter().filter(|p| p.kind == k).count();
        // Two lines for the paragraph, one each for the others.
        assert_eq!((kinds("missing"), kinds("extra")), (4, 2), "{found:#?}");
    }
}
