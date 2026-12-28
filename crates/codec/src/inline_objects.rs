//! Tables, pictures, equations and text boxes: where they sit in a paragraph, and
//! the small text codecs the Markdown carrier needs for them.
//!
//! An equation is part of the sentence it is typed in, so its position
//! matters as much as its script; a table hangs off the line it is
//! anchored in. The IR marks the spot with U+FFFC in `Paragraph::text`;
//! this module pairs those marks with controls.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use hwp_transpiler_core::ir::body::ObjectLayout;
use hwp_transpiler_core::ir::{Control, ControlKind, IrDocument, Paragraph};

use crate::hwp::streams::paragraph_text::control_offsets;

pub(crate) const MARK: char = '\u{FFFC}';
const PARA_TEXT: u16 = 0x0043;

pub(crate) fn is_inline_object(c: &Control) -> bool {
    matches!(c.kind, ControlKind::Equation(_) | ControlKind::TextBox(_))
}

/// Whether a U+FFFC in the text stands for this control.
pub(crate) fn is_marked(c: &Control) -> bool {
    !matches!(c.kind, ControlKind::Unknown { .. })
}

/// `(control index, UTF-16 offset in para.text)` for every table,
/// picture, equation and text box, in text order.
///
/// HWP5 paragraphs carry a mark for *every* control, and the raw
/// PARA_TEXT says which is which. Elsewhere only these are
/// marked, so the k-th mark belongs to the k-th of them; one whose
/// mark was edited away goes to the end of the paragraph.
pub(crate) fn offsets(para: &Paragraph) -> Vec<(usize, u32)> {
    let objects: Vec<usize> = (0..para.controls.len())
        .filter(|&i| is_marked(&para.controls[i]))
        .collect();
    if objects.is_empty() {
        return Vec::new();
    }
    let end = para.text.encode_utf16().count() as u32;
    let raw = para.raw_records.iter().find(|r| r.tag == PARA_TEXT);
    if let Some(at) = raw.map(control_offsets) {
        if at.len() == para.controls.len() {
            return objects.into_iter().map(|i| (i, at[i].min(end))).collect();
        }
    }
    let mut marks = Vec::new();
    let mut pos = 0u32;
    for c in para.text.chars() {
        if c == MARK {
            marks.push(pos);
        }
        pos += c.len_utf16() as u32;
    }
    objects
        .into_iter()
        .enumerate()
        .map(|(k, i)| (i, marks.get(k).copied().unwrap_or(end)))
        .collect()
}

/// Visit every paragraph of a list, nested ones included.
pub(crate) fn walk<'a>(paragraphs: &'a [Paragraph], visit: &mut impl FnMut(&'a Paragraph)) {
    for p in paragraphs {
        visit(p);
        for list in p.controls.iter().flat_map(|c| c.kind.paragraph_lists()) {
            walk(list, visit);
        }
    }
}

pub(crate) fn walk_mut(paragraphs: &mut [Paragraph], visit: &mut impl FnMut(&mut Paragraph)) {
    for p in paragraphs {
        visit(p);
        for list in p.controls.iter_mut().flat_map(|c| c.kind.paragraph_lists_mut()) {
            walk_mut(list, visit);
        }
    }
}

/// Equations and text boxes in a paragraph list, nested ones included.
pub(crate) fn count(paragraphs: &[Paragraph]) -> usize {
    let mut n = 0;
    walk(paragraphs, &mut |p| n += p.controls.iter().filter(|c| is_inline_object(c)).count());
    n
}

/// Pictures with a caption of their own paragraphs.
pub(crate) fn count_captions(paragraphs: &[Paragraph]) -> usize {
    let captioned = |c: &&Control| matches!(&c.kind, ControlKind::Picture(p) if !p.caption.is_empty());
    let mut n = 0;
    walk(paragraphs, &mut |p| n += p.controls.iter().filter(captioned).count());
    n
}

/// A caption as one line, in the form the HWP5 reader gives it: U+FFFC
/// where the running number goes.
pub(crate) fn caption_text(caption: &[Paragraph]) -> Option<String> {
    let mut lines = Vec::new();
    for p in caption {
        let mut line: Vec<u16> = p.text.encode_utf16().collect();
        for x in p.inline_xml.iter().rev().filter(|x| x.xml.contains("<hp:autoNum ")) {
            line.insert((x.at as usize).min(line.len()), MARK as u16);
        }
        let line = String::from_utf16_lossy(&line).trim().replace('\n', " ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    (!lines.is_empty()).then(|| lines.join(" "))
}

pub(crate) fn layout_attr(l: &ObjectLayout) -> String {
    let m = l.out_margin;
    format!(
        "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        l.attribute, l.vert_offset, l.horz_offset, l.width, l.height, l.z_order, m[0], m[1], m[2], m[3]
    )
}

pub(crate) fn parse_layout_attr(v: &str) -> Option<ObjectLayout> {
    let n: Vec<i64> = v.split(':').filter_map(|s| s.trim().parse().ok()).collect();
    (n.len() == 10).then(|| ObjectLayout {
        attribute: n[0] as u32,
        vert_offset: n[1] as i32,
        horz_offset: n[2] as i32,
        width: n[3] as u32,
        height: n[4] as u32,
        z_order: n[5] as i32,
        out_margin: [n[6] as u16, n[7] as u16, n[8] as u16, n[9] as u16],
    })
}

/// Shell segments as one attribute value. NUL can't occur in XML, so
/// it separates them.
pub(crate) fn encode_shell(shell: &[String]) -> String {
    STANDARD.encode(shell.join("\0"))
}

pub(crate) fn decode_shell(v: &str) -> Option<Vec<String>> {
    let text = String::from_utf8(STANDARD.decode(v).ok()?).ok()?;
    Some(text.split('\0').map(str::to_string).collect())
}

/// For the human Markdown: write equations that share a paragraph with
/// text as `$…$` at their place in the sentence. Equations standing
/// alone stay controls and become display blocks. `None` when the
/// document has none of the former.
pub(crate) fn with_sentence_math(doc: &IrDocument) -> Option<IrDocument> {
    fn any(paragraphs: &[Paragraph]) -> bool {
        paragraphs.iter().any(|p| {
            in_sentence(p)
                || p.controls.iter().any(|c| match &c.kind {
                    ControlKind::Table(t) => t.cells.iter().any(|c| any(&c.paragraphs)),
                    ControlKind::TextBox(b) => b.bodies.iter().any(|b| any(b)),
                    _ => false,
                })
        })
    }
    fn rewrite(paragraphs: &mut [Paragraph]) {
        for p in paragraphs {
            if in_sentence(p) {
                write_math_into_text(p);
            }
            for c in &mut p.controls {
                match &mut c.kind {
                    ControlKind::Table(t) => {
                        t.cells.iter_mut().for_each(|c| rewrite(&mut c.paragraphs))
                    }
                    ControlKind::TextBox(b) => b.bodies.iter_mut().for_each(|b| rewrite(b)),
                    _ => {}
                }
            }
        }
    }
    if !doc.sections.iter().any(|s| any(&s.paragraphs)) {
        return None;
    }
    let mut doc = doc.clone();
    for s in &mut doc.sections {
        rewrite(&mut s.paragraphs);
    }
    Some(doc)
}

fn in_sentence(p: &Paragraph) -> bool {
    p.controls
        .iter()
        .any(|c| matches!(&c.kind, ControlKind::Equation(e) if !e.script.trim().is_empty()))
        && p.text.chars().any(|c| c != MARK && !c.is_whitespace())
}

fn write_math_into_text(p: &mut Paragraph) {
    let mut insert: Vec<(u32, String)> = Vec::new();
    let mut taken = Vec::new();
    for (i, at) in offsets(p) {
        if let ControlKind::Equation(e) = &p.controls[i].kind {
            let script = e.script.trim();
            if script.is_empty() {
                continue;
            }
            let latex = hwp_transpiler_core::formula::to_latex(script);
            let body = if latex.is_empty() { script } else { &latex };
            insert.push((at, format!("${}$", body.replace(['\n', '\r'], " "))));
            taken.push(i);
        }
    }
    // Runs count raw PARA_TEXT units in HWP5; bring them onto the text
    // before shifting, since the raw record no longer describes it.
    if let Some(raw) = p.raw_records.iter().find(|r| r.tag == PARA_TEXT) {
        let map = crate::hwp::streams::paragraph_text::raw_to_text_offsets(raw);
        for r in &mut p.char_shape_runs {
            r.start = map.get(r.start as usize).or(map.last()).copied().unwrap_or(0);
        }
        p.raw_records.retain(|r| r.tag != PARA_TEXT);
    }
    let old: Vec<u16> = p.text.encode_utf16().collect();
    let mut text: Vec<u16> = Vec::with_capacity(old.len());
    let mut from = 0usize;
    let mut moved: Vec<(u32, u32)> = Vec::new();
    for (at, math) in &insert {
        let at = *at as usize;
        text.extend(&old[from..at]);
        text.extend(math.encode_utf16());
        from = at + (old.get(at) == Some(&(MARK as u16))) as usize;
        moved.push((from as u32, text.len() as u32));
    }
    text.extend(&old[from..]);
    for r in &mut p.char_shape_runs {
        if let Some((old_end, new_end)) = moved.iter().rev().find(|(o, _)| r.start >= *o) {
            r.start = r.start - old_end + new_end;
        }
    }
    p.text = String::from_utf16_lossy(&text);
    let mut i = 0;
    p.controls.retain(|_| {
        i += 1;
        !taken.contains(&(i - 1))
    });
}
