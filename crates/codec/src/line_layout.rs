//! Where the source broke its lines, for sections rebuilt from the
//! Markdown.
//!
//! Hangul lays a paragraph out again when it comes without line data,
//! and the result is not what it saved: a 188-page document becomes 192
//! pages. With the data it keeps the lines, and still moves what
//! follows when a paragraph before it has grown (checked in Hangul
//! 2014). So only edited paragraphs have to go without.
//!
//! The assets block lists every paragraph with a key made from all that
//! bears on its lines. On import the list is matched with the paragraphs
//! there are now, and those with the same key get their lines back.

use hwp_transpiler_core::ir::{ControlKind, LineSegment, Paragraph, Section};

use crate::edit_color::Copies;
use crate::inline_objects::{layout_attr, walk, walk_mut};

pub(crate) type Lines = Vec<(u64, Vec<LineSegment>)>;

struct Hash(u64);

impl Hash {
    fn add(&mut self, bytes: &[u8]) {
        // The end mark keeps "ab","c" and "a","bc" apart.
        for b in bytes.iter().copied().chain([0xff]) {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn num(&mut self, n: impl Into<i64>) {
        self.add(&n.into().to_le_bytes());
    }
}

/// One key per paragraph, in the order of `walk`. `room` is what the
/// paragraphs are laid out in. The row of a cell has no bearing on its
/// lines, but was part of the key in files up to December 2026 (`rows`).
fn keys(paragraphs: &[Paragraph], room: u64, rows: bool, out: &mut Vec<u64>) {
    for p in paragraphs {
        let slot = out.len();
        out.push(0);
        let mut h = Hash(room);
        h.add(crate::export::markdown_llm::paragraph_signature(p).as_bytes());
        for c in &p.controls {
            // What is inside counts too: the line is as high as the object.
            let mut inside = |list: &[Paragraph], room: u64, h: &mut Hash| {
                let from = out.len();
                keys(list, room, rows, out);
                out[from..].iter().for_each(|k| h.add(&k.to_le_bytes()));
            };
            match &c.kind {
                ControlKind::Table(t) => {
                    h.add(b"tbl");
                    h.add(t.layout.as_ref().map(layout_attr).unwrap_or_default().as_bytes());
                    t.padding.iter().for_each(|n| h.num(*n));
                    h.num(t.cell_spacing);
                    for cell in &t.cells {
                        let mut room = Hash(0xcbf2_9ce4_8422_2325);
                        room.num(cell.col);
                        if rows {
                            room.num(cell.row);
                        }
                        room.num(cell.col_span);
                        if rows {
                            room.num(cell.row_span);
                        }
                        cell.padding_hwpu.iter().for_each(|n| room.num(*n));
                        room.num(cell.width_hwpu);
                        h.num(cell.height_hwpu);
                        h.add(&room.0.to_le_bytes());
                        inside(&cell.paragraphs, room.0, &mut h);
                    }
                }
                ControlKind::Picture(pic) => {
                    h.add(b"pic");
                    h.num(pic.width_hwpu);
                    h.num(pic.height_hwpu);
                    h.add(crate::xml_parts::join(&pic.shell).as_bytes());
                    inside(&pic.caption, 1, &mut h);
                }
                ControlKind::Equation(eq) => {
                    h.add(b"eq");
                    h.add(eq.script.trim().as_bytes());
                    h.num(eq.size_hwpu);
                    h.add(eq.layout.as_ref().map(layout_attr).unwrap_or_default().as_bytes());
                }
                ControlKind::TextBox(b) => {
                    h.add(b"box");
                    h.add(crate::xml_parts::join(&b.shell).as_bytes());
                    b.bodies.iter().for_each(|body| inside(body, 2, &mut h));
                }
                ControlKind::Unknown { .. } => {}
            }
        }
        out[slot] = h.0;
    }
}

/// The lines of a section as the source has them.
pub(crate) fn collect(section: &Section) -> Lines {
    // The HWPX reader leaves them in the XML.
    let parsed = section
        .stream_bytes
        .as_deref()
        .filter(|b| crate::hwpx::writer::looks_like_xml(b))
        .and_then(|b| crate::hwpx::section_xml::parse_section_with_lines(b).ok());
    let paragraphs = &parsed.as_ref().unwrap_or(section).paragraphs;
    let mut all = Vec::new();
    keys(paragraphs, 0, false, &mut all);
    let mut lines = Vec::with_capacity(all.len());
    walk(paragraphs, &mut |p| lines.push(p.line_segments.clone()));
    if lines.iter().all(Vec::is_empty) {
        return Lines::new();
    }
    all.into_iter().zip(lines).collect()
}

/// Give the paragraphs that are as they were their lines, and take them
/// from the rest.
pub(crate) fn restore(paragraphs: &mut [Paragraph], source: &Lines, colors: Option<&Copies>) {
    let before: Vec<u64> = source.iter().map(|l| l.0).collect();
    let known: std::collections::HashSet<u64> = before.iter().copied().collect();
    let plain = colors.map(|c| c.without(paragraphs));
    let [now, old] = [false, true].map(|rows| {
        let mut all = Vec::new();
        keys(plain.as_deref().unwrap_or(paragraphs), 0, rows, &mut all);
        all
    });
    let familiar = |list: &[u64]| list.iter().filter(|k| known.contains(k)).count();
    let now = if familiar(&old) > familiar(&now) { old } else { now };
    let mut lines = vec![None; now.len()];
    for (a, b) in matches(&before, &now) {
        lines[b] = Some(&source[a].1);
    }
    let mut lines = lines.into_iter();
    walk_mut(paragraphs, &mut |p| {
        p.line_segments = lines.next().flatten().cloned().unwrap_or_default();
    });
}

/// Pairs of a longest common subsequence (Myers), or only the common
/// start and end if the lists have too little in common.
pub(crate) fn matches(a: &[u64], b: &[u64]) -> Vec<(usize, usize)> {
    const MOST_EDITS: usize = 3000;
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (ra, rb) = (&a[start..], &b[start..]);
    let end = ra.iter().rev().zip(rb.iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&ra[..ra.len() - end], &rb[..rb.len() - end]);
    let mut pairs: Vec<_> = (0..start).map(|i| (i, i)).collect();
    pairs.extend((0..end).map(|i| (a.len() - end + i, b.len() - end + i)));
    if ma.is_empty() || mb.is_empty() {
        return pairs;
    }

    // `reach[k + d]`: how far into `ma` diagonal k gets with d edits.
    let (n, m) = (ma.len() as isize, mb.len() as isize);
    let mut trace: Vec<Vec<i32>> = Vec::new();
    let step = |last: Option<&Vec<i32>>, d: isize, k: isize| -> (isize, isize) {
        let Some(last) = last else { return (0, 0) };
        let at = |k: isize| last.get((k + d - 1) as usize).map_or(-1, |x| *x as isize);
        // Down from k + 1 (an insertion) or right from k - 1.
        if k == -d || k != d && at(k - 1) < at(k + 1) {
            (at(k + 1), k + 1)
        } else {
            (at(k - 1) + 1, k - 1)
        }
    };
    let mut found = None;
    'search: for d in 0..=((n + m) as usize).min(MOST_EDITS) as isize {
        let mut reach = vec![-1i32; 2 * d as usize + 1];
        for k in (-d..=d).step_by(2) {
            let mut x = step(trace.last(), d, k).0;
            while x < n && x - k < m && x - k >= 0 && ma[x as usize] == mb[(x - k) as usize] {
                x += 1;
            }
            reach[(k + d) as usize] = x as i32;
            if x >= n && x - k >= m {
                found = Some((d, k));
                trace.push(reach);
                break 'search;
            }
        }
        trace.push(reach);
    }
    let Some((mut d, mut k)) = found else { return pairs };
    loop {
        let x = trace[d as usize][(k + d) as usize] as isize;
        let (from, came) = step(d.checked_sub(1).and_then(|p| trace.get(p as usize)), d, k);
        pairs.extend((from..x).map(|x| (start + x as usize, start + (x - k) as usize)));
        if d == 0 {
            return pairs;
        }
        (d, k) = (d - 1, came);
    }
}

/// `key lines` per row, the lines as in `lineseg=`.
pub(crate) fn encode(lines: &Lines) -> String {
    lines
        .iter()
        .map(|(key, segs)| format!("{key:x} {}\n", crate::lineseg_codec::encode(segs)))
        .collect()
}

pub(crate) fn decode(text: &str) -> Lines {
    text.lines()
        .filter_map(|row| {
            let (key, segs) = row.split_once(' ')?;
            Some((u64::from_str_radix(key, 16).ok()?, crate::lineseg_codec::decode(segs)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{collect, keys, matches, restore, walk};
    use hwp_transpiler_core::ir::Reader;

    fn common(a: &str, b: &str) -> String {
        let ids = |s: &str| s.bytes().map(u64::from).collect::<Vec<_>>();
        let mut pairs = matches(&ids(a), &ids(b));
        pairs.sort_unstable();
        assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1), "{pairs:?}");
        assert!(pairs.iter().all(|(x, y)| a.as_bytes()[*x] == b.as_bytes()[*y]));
        pairs.iter().map(|(x, _)| a.as_bytes()[*x] as char).collect()
    }

    #[test]
    fn finds_what_stayed() {
        assert_eq!(common("abcdef", "abcdef"), "abcdef");
        assert_eq!(common("abcdef", "abXdef"), "abdef");
        assert_eq!(common("abcdef", "abcXYdef"), "abcdef");
        assert_eq!(common("abcdef", "aef"), "aef");
        assert_eq!(common("abcdefgh", "aXcdYYfZh"), "acdfh");
        assert_eq!(common("abcabba", "cbabac").len(), 4);
        assert_eq!(common("abc", "xyz"), "");
        assert_eq!(common("", "abc"), "");
        assert_eq!(common("aab", "ab").len(), 2);
    }

    #[test]
    fn takes_the_keys_of_older_files() {
        let plan = include_bytes!("../../../docs/examples/plan.hwpx");
        let mut section = crate::hwpx::HwpxReader.read(plan).unwrap().sections.remove(0);
        let new = collect(&section);
        let mut old = Vec::new();
        keys(&section.paragraphs, 0, true, &mut old);
        let old = old.into_iter().zip(&new).map(|(key, (_, lines))| (key, lines.clone())).collect();
        for source in [&new, &old] {
            restore(&mut section.paragraphs, source, None);
            let mut lines = Vec::new();
            walk(&section.paragraphs, &mut |p| lines.push(p.line_segments.clone()));
            assert!(lines.iter().eq(new.iter().map(|l| &l.1)));
        }
    }
}
