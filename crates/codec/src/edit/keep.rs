//! Keeping the source's own XML wherever nothing was edited.
//!
//! The writer builds a section from what the export says, and the export
//! doesn't say everything: a comment on an equation, an attribute nobody
//! reads. To a page it makes no difference, but it isn't the author's
//! file any more. So the section is written twice, once without the
//! edits. What came out the same both times wasn't touched by them, and
//! goes back to what the source has there; the rest is as written.
//!
//! [`section`] gives up (`None`) where the three don't line up. The
//! caller checks the result like any other file.

use std::borrow::Cow;
use std::collections::HashSet;

use crate::line_layout::matches;

/// The section `new`, with all of `old` that is the same in `base` and
/// `new`. `base` is `old` after a round trip, `new` the same with edits.
pub(super) fn section(old: &str, base: &str, new: &str) -> Option<String> {
    let (base, new) = (unnumbered(base), unnumbered(new));
    let (old_root, base_root, new_root) = (parse(old)?, parse(&base)?, parse(&new)?);
    let mut out = old[..old_root.start].to_string();
    out.push_str(&merge_same(&old_root, &base_root, &new_root)?);
    out.push_str(&old[old_root.end..]);

    // The prefixes have to mean the same in all of them.
    for (name, value) in base_root.attrs() {
        let Some(prefix) = name.strip_prefix("xmlns:") else { continue };
        let same = match old_root.attr(name) {
            Some(v) => v == value,
            None => !out.contains(&format!("<{prefix}:")),
        };
        if !same {
            return None;
        }
    }
    let known: HashSet<&str> = images(&base).chain(images(&new)).collect();
    let all_known = images(&out).all(|i| known.contains(i));
    all_known.then_some(out)
}

fn images(xml: &str) -> impl Iterator<Item = &str> {
    xml.split("binaryItemIDRef=\"").skip(1).filter_map(|x| x.split('"').next())
}

/// The writer numbers the paragraphs, so that one more changes all that
/// follow it.
fn unnumbered(xml: &str) -> String {
    const ID: &str = "<hp:p id=\"";
    let mut out = String::with_capacity(xml.len());
    for (i, piece) in xml.split(ID).enumerate() {
        match piece.split_once('"') {
            Some((_, rest)) if i > 0 => out.push_str(&format!("{ID}0\"{rest}")),
            _ => out.push_str(piece),
        }
    }
    out
}

/// An element, as a piece of the text it is in.
struct Element<'a> {
    text: &'a str,
    start: usize,
    end: usize,
    /// Of the opening tag, from `start`.
    open: usize,
    kids: Vec<Element<'a>>,
    /// Whether there is text between the tags.
    mixed: bool,
}

impl<'a> Element<'a> {
    fn raw(&self) -> &'a str {
        &self.text[self.start..self.end]
    }

    fn tag(&self) -> &'a str {
        &self.text[self.start..self.start + self.open]
    }

    fn name(&self) -> &'a str {
        let tag = &self.tag()[1..];
        &tag[..tag.find([' ', '\t', '\r', '\n', '/', '>']).unwrap_or(tag.len())]
    }

    fn attrs(&self) -> Vec<(&'a str, &'a str)> {
        let mut rest = &self.tag()[1 + self.name().len()..];
        let mut out = Vec::new();
        while let Some((name, after)) = rest.split_once('=') {
            let after = after.trim_start();
            let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else { break };
            let Some(len) = after[1..].find(quote) else { break };
            out.push((name.trim(), &after[..len + 2]));
            rest = &after[len + 2..];
        }
        out
    }

    fn attr(&self, name: &str) -> Option<&'a str> {
        self.attrs().into_iter().find(|a| a.0 == name).map(|a| a.1)
    }

    fn kid(&self, name: &str) -> Option<&Element<'a>> {
        self.kids.iter().find(|k| k.name() == name)
    }

    fn holds_paragraphs(&self) -> bool {
        matches!(self.name(), "hs:sec" | "hp:subList")
    }
}

fn parse(text: &str) -> Option<Element<'_>> {
    let mut open: Vec<Element> = Vec::new();
    let mut at = 0;
    loop {
        let from = at + text[at..].find('<')?;
        if let Some(e) = open.last_mut() {
            e.mixed |= !text[at..from].trim().is_empty();
        }
        let rest = &text[from..];
        if let Some(len) = [("<?", "?>"), ("<!--", "-->"), ("<!", ">")]
            .iter()
            .find(|(a, _)| rest.starts_with(a))
            .map(|(_, z)| rest.find(z).map(|i| i + z.len()))
        {
            // Inside an element there is no telling what it is for.
            if let Some(e) = open.last_mut() {
                e.mixed = true;
            }
            at = from + len?;
            continue;
        }
        let len = tag_len(rest)?;
        at = from + len;
        let done = if rest.starts_with("</") {
            let mut e = open.pop()?;
            if rest[2..len - 1].trim_end() != e.name() {
                return None;
            }
            e.end = at;
            e
        } else {
            let e = Element { text, start: from, end: at, open: len, kids: Vec::new(), mixed: false };
            if !rest[..len].ends_with("/>") {
                open.push(e);
                continue;
            }
            e
        };
        match open.last_mut() {
            Some(parent) => parent.kids.push(done),
            None => return Some(done),
        }
    }
}

/// `>` may stand in an attribute.
fn tag_len(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in tag.bytes().enumerate() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, b'"' | b'\'') => quote = Some(c),
            None if c == b'>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

/// `new`, as far as it is another than `base`, and `old` for the rest.
/// Where the three don't line up, all of `new`.
fn merge<'a>(old: &Element<'a>, base: &Element, new: &Element<'a>) -> Cow<'a, str> {
    merge_same(old, base, new).unwrap_or_else(|| new.raw().into())
}

fn merge_same<'a>(old: &Element<'a>, base: &Element, new: &Element<'a>) -> Option<Cow<'a, str>> {
    if base.raw() == new.raw() {
        return Some(old.raw().into());
    }
    if old.name() != base.name() || base.name() != new.name() {
        return None;
    }
    let inner = match new.name() {
        "hp:p" => return paragraph(old, base, new).map(Cow::from),
        "hp:tbl" => table(old, base, new)?,
        _ if new.holds_paragraphs() => paragraphs(old, base, new)?,
        _ if old.mixed || base.mixed || new.mixed => return None,
        _ => children(old, base, new).into_iter().map(|c| c.1).collect(),
    };
    Some(element(old, base, new, &inner).into())
}

/// The element with the attributes it should have, around `inner`.
fn element(old: &Element, base: &Element, new: &Element, inner: &str) -> String {
    let mut attrs = old.attrs();
    for (name, value) in new.attrs() {
        if base.attr(name) == Some(value) {
            continue;
        }
        match attrs.iter_mut().find(|a| a.0 == name) {
            Some(a) => a.1 = value,
            None => attrs.push((name, value)),
        }
    }
    attrs.retain(|(name, _)| new.attr(name).is_some() || base.attr(name).is_none());
    let mut out = format!("<{}", new.name());
    for (name, value) in attrs {
        out.push_str(&format!(" {name}={value}"));
    }
    match inner {
        "" => out.push_str("/>"),
        _ => out.push_str(&format!(">{inner}</{}>", new.name())),
    }
    out
}

/// Merged children, with their names, of an element that is neither text
/// nor a list of paragraphs. A table's rows are left out.
fn children<'a>(old: &Element<'a>, base: &Element<'_>, new: &Element<'a>) -> Vec<(&'a str, Cow<'a, str>)> {
    fn of<'e, 'a>(e: &'e Element<'a>) -> Vec<&'e Element<'a>> {
        e.kids.iter().filter(|k| k.name() != ROW).collect()
    }
    let (o, b, n) = (of(old), of(base), of(new));
    let names = |list: &[&Element]| -> Vec<u64> { list.iter().map(|e| hash(e.name())).collect() };
    let (on, bn, nn) = (names(&o), names(&b), names(&n));
    let old_of = pairs(&bn, &on);
    if bn == nn {
        // The same ones: the source's, with those that only it has.
        let all = o.iter().enumerate().map(|(i, e)| match old_of.iter().position(|x| *x == Some(i)) {
            Some(k) => (e.name(), merge(e, b[k], n[k])),
            None => (e.name(), e.raw().into()),
        });
        return all.collect();
    }
    let all = n.iter().zip(pairs(&nn, &bn)).map(|(e, k)| match k.and_then(|k| Some((k, old_of[k]?))) {
        Some((k, i)) => (e.name(), merge(o[i], b[k], e)),
        None => (e.name(), e.raw().into()),
    });
    all.collect()
}

/// What is in a paragraph's runs besides text.
fn objects<'e, 'a>(p: &'e Element<'a>) -> Vec<&'e Element<'a>> {
    p.kids.iter().filter(|k| k.name() == "hp:run").flat_map(|r| &r.kids).filter(|k| k.name() != "hp:t").collect()
}

/// For each object, its run's tag and character shape.
fn looks<'a>(p: &Element<'a>) -> Vec<(&'a str, Option<&'a str>)> {
    let runs = p.kids.iter().filter(|k| k.name() == "hp:run");
    runs.flat_map(|r| r.kids.iter().filter(|k| k.name() != "hp:t").map(|_| (r.tag(), r.attr("charPrIDRef")))).collect()
}

/// A paragraph's runs, with only the names of its objects.
fn runs(p: &Element) -> String {
    let empty: Vec<String> = objects(p).iter().map(|o| format!("<{}/>", o.name())).collect();
    with_objects(p, &empty)
}

/// A paragraph's runs with these for its objects.
fn with_objects(p: &Element, objects_xml: &[impl AsRef<str>]) -> String {
    let mut out = String::new();
    let mut at = p.start + p.open;
    for (o, xml) in objects(p).iter().zip(objects_xml) {
        out.push_str(&p.text[at..o.start]);
        out.push_str(xml.as_ref());
        at = o.end;
    }
    let lines = p.kid(LINES).map_or_else(|| p.end - closing(p), |l| l.start);
    out.push_str(p.text.get(at..lines).unwrap_or(""));
    out
}

const LINES: &str = "hp:linesegarray";
const ROW: &str = "hp:tr";

fn closing(e: &Element) -> usize {
    if e.tag().ends_with("/>") { 0 } else { e.raw().len() - e.raw().rfind("</").unwrap_or(0) }
}

fn paragraph(old: &Element, base: &Element, new: &Element) -> Option<String> {
    let (o, b, n) = (objects(old), objects(base), objects(new));
    // Where the line data doesn't close the paragraph, this can't tell.
    if [old, base, new].iter().any(|p| p.kids.iter().rev().skip(1).any(|k| k.name() == LINES)) {
        return None;
    }
    let names = |list: &[&Element]| -> Vec<u64> { list.iter().map(|e| hash(e.name())).collect() };
    let raws = |list: &[&Element]| -> Vec<u64> { list.iter().map(|e| hash(e.raw())).collect() };
    let (on, bn, nn) = (names(&o), names(&b), names(&n));
    let old_of = pairs(&bn, &on);
    let mut inner;
    if runs(base) == runs(new) {
        // Only something inside an object is another.
        let mut merged = Vec::new();
        for (i, e) in o.iter().enumerate() {
            merged.push(match old_of.iter().position(|x| *x == Some(i)) {
                Some(k) => merge(e, b[k], n[k]),
                None => e.raw().into(),
            });
        }
        inner = with_objects(old, &merged);
        let same = b.iter().zip(&n).all(|(x, y)| x.raw() == y.raw());
        let line = |p: &Element| p.kid(LINES).map(|l| l.raw().to_string());
        if line(base) != line(new) {
            inner.push_str(&line(new).unwrap_or_default());
        } else if same || line(base).is_some() {
            inner.push_str(&line(old).unwrap_or_default());
        }
    } else {
        let base_of = match bn == nn {
            true => (0..n.len()).map(Some).collect(),
            false => pairs(&raws(&n), &raws(&b)),
        };
        let (or, nr) = (looks(old), looks(new));
        let mut merged: Vec<Cow<str>> = Vec::new();
        for (at, (e, k)) in n.iter().zip(base_of).enumerate() {
            let Some((k, i)) = k.and_then(|k| Some((k, old_of[k]?))) else {
                merged.push(e.raw().into());
                continue;
            };
            let xml = merge(o[i], b[k], e);
            // No edit changes the look of an object, such as a footnote's
            // number, but next to edited text the writer may lose its run.
            let moved = or[i].1 != nr[at].1;
            merged.push(match moved {
                true => format!("</hp:run>{}{xml}</hp:run>{}", or[i].0, nr[at].0).into(),
                false => xml,
            });
        }
        inner = with_objects(new, &merged);
        // Runs left with nothing in them, but for the last: that one gives
        // an empty line its height.
        for tag in nr.iter().map(|l| l.0).collect::<HashSet<_>>() {
            inner = inner.replace(&format!("{tag}</hp:run><hp:run "), "<hp:run ");
        }
        inner.push_str(new.kid(LINES).map_or("", |l| l.raw()));
    }
    Some(element(old, base, new, &inner))
}

fn paragraphs(old: &Element, base: &Element, new: &Element) -> Option<String> {
    let only = |e: &Element| !e.mixed && e.kids.iter().all(|k| k.name() == "hp:p");
    if old.kids.len() != base.kids.len() || ![old, base, new].into_iter().all(only) {
        return None;
    }
    let list = |e: &Element| -> Vec<u64> { e.kids.iter().map(|k| hash(k.raw())).collect() };
    let like = |i: usize, j: usize| alike(&new.kids[i], &base.kids[j]);
    let mut out = String::new();
    for (p, k) in new.kids.iter().zip(aligned(&list(new), &list(base), like)) {
        match k {
            Some(k) => out.push_str(&merge(&old.kids[k], &base.kids[k], p)),
            None => out.push_str(p.raw()),
        }
    }
    Some(out)
}

/// From 0 to 1, how much two paragraphs have in common.
fn alike(a: &Element, b: &Element) -> f32 {
    let names = |p: &Element| -> Vec<String> { objects(p).iter().map(|o| o.name().to_string()).collect() };
    let (na, nb) = (names(a), names(b));
    if na != nb {
        return 0.0;
    }
    let (x, y) = (runs(a), runs(b));
    let same = x.bytes().zip(y.bytes()).take_while(|(p, q)| p == q).count();
    let rest = x.len().min(y.len()) - same;
    let tail = x.bytes().rev().zip(y.bytes().rev()).take(rest).take_while(|(p, q)| p == q).count();
    let share = (same + tail) as f32 / x.len().max(y.len()).max(1) as f32;
    if na.is_empty() { share } else { share.max(0.5) }
}

fn table(old: &Element, base: &Element, new: &Element) -> Option<String> {
    fn rows<'e, 'a>(t: &'e Element<'a>) -> Vec<&'e Element<'a>> {
        t.kids.iter().filter(|k| k.name() == ROW).collect()
    }
    let (o, b, n) = (rows(old), rows(base), rows(new));
    let lines_up = o.len() == b.len()
        && o.iter().zip(&b).all(|(x, y)| {
            x.kids.len() == y.kids.len()
                && x.kids.iter().zip(&y.kids).all(|(c, d)| address(c) == address(d) && address(c).is_some())
        });
    if !lines_up || [old, base, new].iter().any(|t| t.mixed) {
        return None;
    }
    // A row that only moved is the same row.
    let contents = |r: &Element| -> Vec<u64> { r.kids.iter().map(cell_hash).collect() };
    let of = |list: &[&Element]| -> Vec<Vec<u64>> { list.iter().map(|r| contents(r)).collect() };
    let (bc, nc) = (of(&b), of(&n));
    let whole = |list: &[Vec<u64>]| -> Vec<u64> { list.iter().map(|c| hash(&format!("{c:?}"))).collect() };
    let like = |i: usize, j: usize| {
        let (x, y) = (&nc[i], &bc[j]);
        let same = x.iter().filter(|c| y.contains(c)).count() as f32 / x.len().max(y.len()).max(1) as f32;
        same * 0.7 + if columns(n[i]).eq(columns(b[j])) { 0.3 } else { 0.0 }
    };
    let mut trs = String::new();
    for (r, k) in n.iter().zip(aligned(&whole(&nc), &whole(&bc), like)) {
        let Some(k) = k else {
            trs.push_str(r.raw());
            continue;
        };
        let mut cells = String::new();
        for c in &r.kids {
            let column = address(c).map(|a| a.0);
            match b[k].kids.iter().position(|d| address(d).map(|a| a.0) == column) {
                Some(i) => cells.push_str(&merge(&o[k].kids[i], &b[k].kids[i], c)),
                None => cells.push_str(c.raw()),
            }
        }
        trs.push_str(&element(o[k], b[k], r, &cells));
    }
    // What comes after the rows: a label, if anything.
    let last: Vec<&str> = old.kids.iter().rev().map(Element::name).take_while(|n| *n != ROW).collect();
    let (after, before): (Vec<_>, Vec<_>) =
        children(old, base, new).into_iter().partition(|c| !o.is_empty() && last.contains(&c.0));
    let text = |list: Vec<(&str, Cow<str>)>| -> String { list.into_iter().map(|c| c.1).collect() };
    Some(text(before) + &trs + &text(after))
}

/// A cell's column and row.
fn address<'a>(cell: &Element<'a>) -> Option<(&'a str, &'a str)> {
    let at = cell.kid("hp:cellAddr")?;
    Some((at.attr("colAddr")?, at.attr("rowAddr")?))
}

fn columns<'e>(row: &'e Element) -> impl Iterator<Item = Option<&'e str>> + 'e {
    row.kids.iter().map(|c| address(c).map(|a| a.0))
}

/// What is in a cell and which column it is in.
fn cell_hash(cell: &Element) -> u64 {
    let text = cell.kid("hp:subList").map_or("", |s| s.raw());
    hash(&format!("{:?}{text}", address(cell).map(|a| a.0)))
}

fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// For each of `a` the one of `b` it is the same as, in order.
fn pairs(a: &[u64], b: &[u64]) -> Vec<Option<usize>> {
    let mut out = vec![None; a.len()];
    for (i, j) in matches(a, b) {
        out[i] = Some(j);
    }
    out
}

/// [`pairs`], and between those the ones most alike.
fn aligned(a: &[u64], b: &[u64], like: impl Fn(usize, usize) -> f32) -> Vec<Option<usize>> {
    const ENOUGH: f32 = 0.3;
    const MOST: usize = 40_000;
    let mut out = pairs(a, b);
    let mut fixed: Vec<(usize, usize)> = out.iter().enumerate().filter_map(|(i, j)| Some((i, (*j)?))).collect();
    fixed.push((a.len(), b.len()));
    let (mut i0, mut j0) = (0, 0);
    for (i1, j1) in fixed {
        let (rows, cols) = (i1 - i0, j1 - j0);
        if rows > 0 && cols > 0 && rows * cols <= MOST {
            // `best[i][j]`: the most that the rest from i and j come to.
            let score: Vec<Vec<f32>> =
                (0..rows).map(|i| (0..cols).map(|j| like(i0 + i, j0 + j)).collect()).collect();
            let mut best = vec![vec![0f32; cols + 1]; rows + 1];
            for i in (0..rows).rev() {
                for j in (0..cols).rev() {
                    let with = if score[i][j] >= ENOUGH { score[i][j] + best[i + 1][j + 1] } else { 0.0 };
                    best[i][j] = with.max(best[i + 1][j]).max(best[i][j + 1]);
                }
            }
            let (mut i, mut j) = (0, 0);
            while i < rows && j < cols {
                if score[i][j] >= ENOUGH && best[i][j] == score[i][j] + best[i + 1][j + 1] {
                    out[i0 + i] = Some(j0 + j);
                    (i, j) = (i + 1, j + 1);
                } else if best[i][j] == best[i + 1][j] {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        }
        (i0, j0) = (i1 + 1, j1 + 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::section;

    fn sec(body: &str) -> String {
        format!(r#"<?xml version="1.0"?><hs:sec xmlns:hp="p" xmlns:hs="s">{body}</hs:sec>"#)
    }

    fn p(id: u32, runs: &str) -> String {
        format!(r#"<hp:p id="{id}" paraPrIDRef="1"><hp:run charPrIDRef="0">{runs}</hp:run></hp:p>"#)
    }

    fn cell(col: u32, row: u32, inner: &str) -> String {
        format!(
            r#"<hp:tc><hp:subList>{}</hp:subList><hp:cellAddr colAddr="{col}" rowAddr="{row}"/></hp:tc>"#,
            p(0, &format!("<hp:t>{inner}</hp:t>"))
        )
    }

    #[test]
    fn only_the_edited_paragraph_is_the_writers() {
        let equation = |more: &str| format!("<hp:equation><hp:script>x</hp:script>{more}</hp:equation>");
        let old = sec(&[
            p(9, &format!("<hp:t>a</hp:t>{}", equation("<hp:shapeComment>c</hp:shapeComment>"))),
            p(9, "<hp:t>b</hp:t>").replace("<hp:p ", r#"<hp:p merged="0" "#),
            p(9, "<hp:t>c</hp:t>"),
        ].concat());
        let base = sec(&[p(1, &format!("<hp:t>a</hp:t>{}", equation(""))), p(2, "<hp:t>b</hp:t>"), p(3, "<hp:t>c</hp:t>")].concat());
        assert_eq!(section(&old, &base, &base).unwrap(), old);

        // Text next to an equation, a paragraph more and one less.
        let new = sec(&[
            p(1, &format!("<hp:t>A</hp:t>{}", equation(""))),
            p(2, "<hp:t>new</hp:t>"),
            p(3, "<hp:t>b</hp:t>"),
        ].concat());
        let expected = old
            .replace("<hp:t>a</hp:t>", "<hp:t>A</hp:t>")
            .replace(&p(9, "<hp:t>c</hp:t>"), "")
            .replace(r#"<hp:p merged="0""#, &format!(r#"{}<hp:p merged="0""#, p(0, "<hp:t>new</hp:t>")));
        assert_eq!(section(&old, &base, &new).unwrap(), expected);
    }

    #[test]
    fn an_object_stays_in_a_run_of_its_own_look() {
        let run = |look: u32, inner: &str| format!(r#"<hp:run charPrIDRef="{look}">{inner}</hp:run>"#);
        let p = |runs: &[String]| sec(&format!(r#"<hp:p id="0">{}</hp:p>"#, runs.concat()));
        let (note, start) = ("<hp:ctrl><hp:footNote/></hp:ctrl>", "<hp:ctrl><hp:newNum/></hp:ctrl>");
        let text = |t: &str| format!("<hp:t>{t}</hp:t>");
        let old = p(&[run(5, &(text("a") + start)), run(6, note), run(7, &text(""))]);
        let base = p(&[run(5, &(text("a") + start)), run(6, note), run(7, "")]);
        let new = p(&[run(9, &text("a")), run(7, &format!("{start}{note}"))]);
        let expected = p(&[run(9, &text("a")), run(5, start), run(6, note), run(7, "")]);
        assert_eq!(section(&old, &base, &new).unwrap(), expected);
    }

    #[test]
    fn a_table_keeps_what_the_writer_does_not_know() {
        let table = |attrs: &str, rows: &[String], after: &str| {
            let rows: String = rows.iter().map(|r| format!("<hp:tr>{r}</hp:tr>")).collect();
            sec(&p(0, &format!("<hp:tbl {attrs}><hp:sz/>{rows}{after}</hp:tbl>")))
        };
        let row = |at: u32, text: &str| cell(0, at, text) + &cell(1, at, "");
        let old = table(r#"kind="NONE" rows="2""#, &[row(0, "a"), row(1, "b")], r#"<hp:label top="1"/>"#);
        let base = table(r#"kind="TABLE" rows="2""#, &[row(0, "a"), row(1, "b")], "");
        let new = table(r#"kind="TABLE" rows="3""#, &[row(0, "a"), row(1, "new"), row(2, "B")], "");
        let expected =
            table(r#"kind="NONE" rows="3""#, &[row(0, "a"), row(1, "new"), row(2, "B")], r#"<hp:label top="1"/>"#);
        assert_eq!(section(&old, &base, &new).unwrap(), expected);
    }

    #[test]
    fn gives_up_where_it_cannot_tell() {
        let (one, two) = (sec(&p(0, "<hp:t>a</hp:t>")), sec(&(p(0, "<hp:t>a</hp:t>") + &p(0, "<hp:t>b</hp:t>"))));
        assert!(section(&two, &one, &sec(&p(0, "<hp:t>c</hp:t>"))).is_none());
        let picture = |id: &str| sec(&p(0, &format!(r#"<hp:pic><hc:img binaryItemIDRef="{id}"/></hp:pic><hp:t>a</hp:t>"#)));
        assert!(section(&picture("old"), &picture("new"), &picture("new")).is_none());
        assert!(section("<a", &one, &one).is_none());
    }
}
