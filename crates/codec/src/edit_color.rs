//! Edited text in the edit colour, but otherwise as it was.
//!
//! An editing agent marks what it changed by pointing `char_shape=` at
//! the one shape the export's `edit-color` line names. That says which
//! records to colour and loses their font and size, so on import each
//! marked record gets a coloured copy of the shape it had. That is in
//! the record's `runs=`, or in the assets block by the record's id, or,
//! for a paragraph that is new, taken from the nearest one like it.

use std::borrow::Cow;
use std::collections::HashMap;

use hwp_transpiler_core::ir::{IrDocument, Paragraph};

use crate::export::markdown_llm::{parse_hex_color, splice_char_shape};
use crate::inline_objects::walk_mut;

/// Record id to character shape.
pub(crate) type Shapes = HashMap<String, u32>;

/// A `PARAGRAPH[…]` or `TEXT[…]` line, taken apart.
struct Record<'a> {
    id: &'a str,
    para_shape: &'a str,
    char_shape: &'a str,
    runs: Option<&'a str>,
    /// `offset:key:shape` for each piece of XML; it goes in the run of
    /// that shape.
    ctrls: Option<&'a str>,
    /// Up to and including the closing bracket.
    head: &'a str,
}

fn record(line: &str) -> Option<Record<'_>> {
    let line = line.trim_start();
    let attrs = line.strip_prefix("PARAGRAPH[").or_else(|| line.strip_prefix("TEXT["))?;
    let end = attrs.find(']')?;
    let head = &line[..line.len() - attrs.len() + end + 1];
    let attrs = &attrs[..end];
    let get = |name: &str| {
        attrs.split(',').find_map(|a| a.trim().strip_prefix(name)?.strip_prefix('=')).map(str::trim)
    };
    let id = attrs.split(',').next()?.trim();
    Some(Record {
        id: id.strip_prefix("id=").unwrap_or(id),
        para_shape: get("para_shape").unwrap_or(""),
        char_shape: get("char_shape")?,
        runs: get("runs"),
        ctrls: get("ctrls"),
        head,
    })
}

/// `id shape` for each record of an export that doesn't list `runs=`.
pub(crate) fn encode(body: &str) -> String {
    body.lines()
        .filter_map(record)
        .filter(|r| r.runs.is_none())
        .map(|r| format!("{} {}\n", r.id, r.char_shape))
        .collect()
}

pub(crate) fn decode(text: &str) -> Shapes {
    text.lines()
        .filter_map(|l| {
            let (id, shape) = l.split_once(' ')?;
            Some((id.to_string(), shape.parse().ok()?))
        })
        .collect()
}

/// The coloured shapes that the marked records of a file need.
pub(crate) struct Copies {
    /// The shape the export added, and the colour.
    mark: u32,
    hex: String,
    /// The k-th copy, `mark + 1 + k`, is of this shape in this colour.
    of: Vec<(u32, String)>,
}

impl Copies {
    fn id(&mut self, base: u32) -> u32 {
        self.in_color(base, self.hex.clone())
    }

    fn in_color(&mut self, base: u32, hex: String) -> u32 {
        let k = self.of.iter().position(|b| b.0 == base && b.1 == hex).unwrap_or_else(|| {
            self.of.push((base, hex));
            self.of.len() - 1
        });
        self.mark + 1 + k as u32
    }

    /// The paragraphs as they would be without any colour of ours: it
    /// has no bearing on their lines.
    pub(crate) fn without(&self, paragraphs: &[Paragraph]) -> Vec<Paragraph> {
        let mut out = paragraphs.to_vec();
        walk_mut(&mut out, &mut |p| {
            let runs = &mut p.char_shape_runs;
            if !runs.iter().any(|r| r.char_shape_id > self.mark) {
                return;
            }
            for r in runs.iter_mut() {
                let copy = r.char_shape_id.checked_sub(self.mark + 1).and_then(|k| self.of.get(k as usize));
                r.char_shape_id = copy.map_or(r.char_shape_id, |c| c.0);
            }
            runs.dedup_by_key(|r| r.char_shape_id);
        });
        out
    }

    /// Add the copies to the document's shapes. If those aren't the ones
    /// of the export, everything marked stays with the shape it names.
    pub(crate) fn add_to(self, doc: &mut IrDocument) {
        const HEADER: &str = "Contents/header.xml";
        if self.of.is_empty() || !self.add(doc, HEADER).unwrap_or(false) {
            let mark = self.mark;
            for section in &mut doc.sections {
                walk_mut(&mut section.paragraphs, &mut |p| {
                    p.char_shape_runs
                        .iter_mut()
                        .filter(|r| r.char_shape_id > mark)
                        .for_each(|r| r.char_shape_id = mark);
                });
            }
        }
    }

    fn add(&self, doc: &mut IrDocument, header: &str) -> Option<bool> {
        let shapes = &doc.doc_info.char_shapes;
        if shapes.len() != self.mark as usize + 1 {
            return None;
        }
        let mut copies = Vec::with_capacity(self.of.len());
        for (base, hex) in &self.of {
            let mut shape = shapes.get(*base as usize)?.clone();
            shape.color = parse_hex_color(hex);
            copies.push(shape);
        }
        if let Some(bytes) = doc.unknown_streams.get_mut(header) {
            let mut xml = String::from_utf8(bytes.clone()).ok()?;
            for (k, (base, hex)) in self.of.iter().enumerate() {
                xml = splice_char_shape(&xml, Some(*base), self.mark + 1 + k as u32, hex)?;
            }
            *bytes = xml.into_bytes();
        }
        doc.doc_info.char_shapes.extend(copies);
        Some(true)
    }
}

/// The shape id and colour of the `edit-color` line.
pub(crate) fn marker(src: &str) -> Option<(u32, String)> {
    let line = src
        .lines()
        .take_while(|l| !l.starts_with("SECTION["))
        .find_map(|l| l.trim().strip_prefix("<!-- hwp-transpiler: edit-color "))?;
    let get = |name: &str| line.split(' ').find_map(|a| a.strip_prefix(name)?.strip_prefix('='));
    Some((get("char_shape")?.parse().ok()?, get("color")?.to_string()))
}

/// Point the marked records at the copies they need. The importer then
/// reads them like any other.
pub(crate) fn resolve<'a>(src: &'a str, shapes: &Shapes) -> (Cow<'a, str>, Option<Copies>) {
    let Some((mark, hex)) = marker(src) else { return (Cow::Borrowed(src), None) };
    let marked = mark.to_string();
    let body = src.find(crate::export::asset_footer::FORMAT_HEADER_ASSETS).unwrap_or(src.len());
    let (body, assets) = src.split_at(body);

    let lines: Vec<&str> = body.split('\n').collect();
    // Per record: its line, what it says, the shape it had, any text.
    let mut records = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let Some(r) = record(line) else { continue };
        let first_run = || {
            r.runs?
                .split('|')
                .find_map(|run| run.split_once(':')?.1.trim().parse().ok().filter(|id| *id != mark))
        };
        let had = if r.char_shape != marked {
            r.char_shape.parse().ok()
        } else {
            first_run().or_else(|| shapes.get(r.id).copied())
        };
        let text = match line.trim_start().starts_with("TEXT[") {
            true => line.trim_end().len() > r.head.len() + 1,
            false => lines[at + 1..]
                .iter()
                .find(|l| !l.trim().is_empty())
                .is_some_and(|l| l.trim_start().starts_with("TEXT: ")),
        };
        records.push((at, r, had, text));
    }

    let mut copies = Copies { mark, hex, of: Vec::new() };
    let mut out: Vec<Cow<str>> = lines.iter().map(|l| Cow::Borrowed(*l)).collect();
    for (i, (at, r, had, _)) in records.iter().enumerate() {
        let in_runs = || {
            let marks = |run: &str| {
                run.split([':', '/']).nth(1).is_some_and(|m| m == marked || m.starts_with('#'))
            };
            r.runs.is_some_and(|v| v.split('|').any(marks))
        };
        if r.char_shape != marked && !in_runs() {
            continue;
        }
        let like = |j: usize| {
            let (_, other, had, text) = records.get(j)?;
            (*text && other.para_shape == r.para_shape).then_some(*had)?
        };
        let nearest = || {
            (1..records.len()).find_map(|d| i.checked_sub(d).and_then(like).or_else(|| like(i + d)))
        };
        let Some(base) = had.or_else(nearest) else { continue };
        let whole = r.char_shape == marked;
        let mut head = r.head.to_string();
        if let Some(runs) = r.runs {
            let mut last = base;
            let new: Vec<String> = runs
                .split('|')
                .map(|run| {
                    let Some((start, id)) = run.split_once(':') else { return run.to_string() };
                    // `mark/shape` says itself what it is a copy of.
                    if let Some((_, base)) = id.split_once('/').filter(|(m, _)| *m == marked) {
                        let Ok(base) = base.parse() else { return run.to_string() };
                        return format!("{start}:{}", copies.id(base));
                    }
                    // So does `#RRGGBB/shape`, in a colour of its own.
                    if let Some((hex, base)) = id.split_once('/').filter(|(m, _)| m.starts_with('#')) {
                        let Ok(base) = base.parse() else { return run.to_string() };
                        return format!("{start}:{}", copies.in_color(base, hex.to_string()));
                    }
                    let Ok(id) = id.trim().parse::<u32>() else { return run.to_string() };
                    if id != mark {
                        last = id;
                    }
                    let id = if whole || id == mark { copies.id(last) } else { id };
                    format!("{start}:{id}")
                })
                .collect();
            head = head.replacen(&format!("runs={runs}"), &format!("runs={}", new.join("|")), 1);
        }
        if whole {
            if let Some(ctrls) = r.ctrls {
                let new: Vec<String> = ctrls
                    .split('|')
                    .map(|c| {
                        let shape = c.rsplit_once(':').filter(|(at, _)| at.contains(':'));
                        match shape.and_then(|(at, id)| Some((at, id.parse::<u32>().ok()?))) {
                            Some((at, id)) => format!("{at}:{}", copies.id(id)),
                            None => c.to_string(),
                        }
                    })
                    .collect();
                head = head.replacen(&format!("ctrls={ctrls}"), &format!("ctrls={}", new.join("|")), 1);
            }
            let id = copies.id(base);
            head = head.replacen(&format!("char_shape={marked}"), &format!("char_shape={id}"), 1);
        }
        out[*at] = Cow::Owned(lines[*at].replacen(r.head, &head, 1));
    }
    if copies.of.is_empty() {
        return (Cow::Borrowed(src), None);
    }
    (Cow::Owned(out.join("\n") + assets), Some(copies))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: &str = "<!-- hwp-transpiler: edit-color char_shape=9 color=#FF0000 -->\n\nSECTION[id=sec-0]\n";

    fn after(records: &str, shapes: &str) -> (String, Vec<u32>) {
        let src = format!("{TOP}{records}");
        let (out, copies) = resolve(&src, &decode(shapes));
        (out[TOP.len()..].to_string(), copies.map(|c| c.of.into_iter().map(|b| b.0).collect()).unwrap_or_default())
    }

    #[test]
    fn marked_records_get_a_copy_of_the_shape_they_had() {
        // By id, and the same copy for the same shape.
        let (out, of) = after(
            "TEXT[par-a,para_shape=1,char_shape=9]: 가\nTEXT[par-b,para_shape=1,char_shape=9]: char_shape=9\n",
            "par-a 4\npar-b 4\n",
        );
        assert_eq!(out, "TEXT[par-a,para_shape=1,char_shape=10]: 가\nTEXT[par-b,para_shape=1,char_shape=10]: char_shape=9\n");
        assert_eq!(of, [4]);
        // From the runs, each with its own.
        let (out, of) = after("PARAGRAPH[id=par-a,para_shape=1,char_shape=9,runs=0:2|3:5|$:2]\nTEXT: 가\n", "");
        assert_eq!(out, "PARAGRAPH[id=par-a,para_shape=1,char_shape=10,runs=0:10|3:11|$:10]\nTEXT: 가\n");
        assert_eq!(of, [2, 5]);
        // XML stays with the run it is in.
        let (out, of) = after("PARAGRAPH[id=par-a,para_shape=1,char_shape=9,runs=0:2|1:5|1:2,ctrls=0:12|1:34:5]\nTEXT: 가나\n", "");
        assert_eq!(out, "PARAGRAPH[id=par-a,para_shape=1,char_shape=10,runs=0:10|1:11|1:10,ctrls=0:12|1:34:11]\nTEXT: 가나\n");
        assert_eq!(of, [2, 5]);
        // Runs that name their shape.
        let (out, of) = after("TEXT[par-a,para_shape=1,char_shape=3,runs=0:9/3|2:3|4:9/5]: 가나다라마\n", "");
        assert_eq!(out, "TEXT[par-a,para_shape=1,char_shape=3,runs=0:10|2:3|4:11]: 가나다라마\n");
        assert_eq!(of, [3, 5]);
        // In a colour of its own, whether anything is marked or not.
        let (out, of) = after("TEXT[par-a,para_shape=1,char_shape=3,runs=0:#0000FF/3|2:3|4:9/3]: 가나다라마\n", "");
        assert_eq!(out, "TEXT[par-a,para_shape=1,char_shape=3,runs=0:10|2:3|4:11]: 가나다라마\n");
        assert_eq!(of, [3, 3]);
        // Only one run marked.
        let (out, of) = after("TEXT[par-a,para_shape=1,char_shape=3,runs=0:3|2:9|4:5]: 가나다라마\n", "");
        assert_eq!(out, "TEXT[par-a,para_shape=1,char_shape=3,runs=0:3|2:10|4:5]: 가나다라마\n");
        assert_eq!(of, [3]);
    }

    #[test]
    fn a_new_record_looks_like_its_neighbour() {
        let near = "TEXT[par-a,para_shape=1,char_shape=3]: 가\nTEXT[par-b,para_shape=2,char_shape=4]: 나\n\
                    TEXT[par-c,para_shape=1,char_shape=6]:\n";
        let (out, of) = after(&format!("{near}TEXT[par-new,para_shape=1,char_shape=9]: 새 글\n"), "");
        assert!(out.ends_with("TEXT[par-new,para_shape=1,char_shape=10]: 새 글\n"), "{out}");
        assert_eq!(of, [3]);
        // Nothing like it: the mark stays.
        let alone = "TEXT[par-new,para_shape=7,char_shape=9]: 새 글\n";
        assert_eq!(after(alone, ""), (alone.to_string(), vec![]));
        // No edits, no copies.
        assert_eq!(after(near, "par-a 3\n"), (near.to_string(), vec![]));
    }
}
