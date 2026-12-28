//! Page numbers for Markdown export, recovered from the layout cache
//! Hancom saved with the document.
//!
//! Neither format stores "paragraph N is on page K". What both keep is
//! the per-line layout (`PARA_LINE_SEG` / `<hp:linesegarray>`), whose
//! `vertpos` is measured from the top of the *current page's* body and
//! so restarts near 0 on every new page. (The spec's "first line on
//! page" flag bit would be simpler, but Hancom leaves it unset.)
//!
//! The one thing the line cache cannot show is a table that runs over
//! several pages: the whole table hangs off a single line of its
//! anchor paragraph. For those, the extra pages are estimated by
//! stacking the table's row heights into the page body height.
//!
//! Page numbers are physical (1 = first page of the file), matching
//! the "N/M쪽" counter in Hancom's status bar — not any printed page
//! number a `쪽 번호` control may restart per section.

use hwp_transpiler_core::ir::{ControlKind, IrDocument, LineSegment, Section, TableCell, TableControl};
use quick_xml::events::Event;
use quick_xml::Reader;

/// Pages a top-level paragraph occupies (1-based, inclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParaPages {
    pub first: u32,
    pub last: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMap {
    /// `sections[s][p]` → pages of top-level paragraph `p` of section `s`.
    pub sections: Vec<Vec<ParaPages>>,
    pub total: u32,
}

impl PageMap {
    pub fn get(&self, section: usize, para: usize) -> Option<ParaPages> {
        self.sections.get(section)?.get(para).copied()
    }
}

/// Emits `<!-- 쪽 N/M -->` markers ahead of the paragraphs that open a
/// page. Shared by the human and LLM exporters so both number pages
/// identically. HTML comments: invisible when rendered, ignored by both
/// importers, plain text to an LLM reading the file.
pub(crate) struct PageMarkers {
    map: Option<PageMap>,
    /// Last page announced. `None` after a multi-page paragraph so the
    /// page it ends on is announced again for what follows.
    current: Option<u32>,
}

impl PageMarkers {
    pub fn new(doc: &IrDocument, enabled: bool) -> Self {
        Self { map: enabled.then(|| page_map(doc)).flatten(), current: Some(0) }
    }

    /// Call after emitting top-level paragraph `para`, with `start` =
    /// `out.len()` from before it. Paragraphs that wrote nothing (blank
    /// lines) get no marker; the next visible one carries it instead.
    pub fn mark_paragraph(&mut self, section: usize, para: usize, out: &mut String, start: usize) {
        let Some(map) = &self.map else { return };
        let Some(pages) = map.get(section, para) else { return };
        if out.len() == start || (self.current == Some(pages.first) && pages.last == pages.first) {
            return;
        }
        let total = map.total;
        let marker = if pages.last > pages.first {
            self.current = None;
            format!("<!-- 쪽 {}–{}/{total} -->\n\n", pages.first, pages.last)
        } else {
            self.current = Some(pages.first);
            format!("<!-- 쪽 {}/{total} -->\n\n", pages.first)
        };
        out.insert_str(start, &marker);
    }
}

/// `None` when the document carries no layout cache at all (built from
/// Markdown, or every paragraph re-laid-out) — no numbers beat guesses.
pub fn page_map(doc: &IrDocument) -> Option<PageMap> {
    let layouts: Vec<SectionLayout> = doc.sections.iter().map(section_layout).collect();
    if layouts.iter().all(|l| l.segments.iter().all(Vec::is_empty)) {
        return None;
    }

    let mut page = 1u32;
    // Lines restart at the top of a new *column* too; only the restart
    // after the last column is a page.
    let mut column = 0u32;
    let mut started = false; // anything placed yet?
    let mut prev: Option<LineSegment> = None;
    let mut sections = Vec::with_capacity(doc.sections.len());

    for (section, layout) in doc.sections.iter().zip(&layouts) {
        let body_h = layout.body_height;
        let mut table_idx = 0usize;
        let mut pages = Vec::with_capacity(section.paragraphs.len());
        let mut columns = crate::hwpx::columns::opening_count(section);
        let next_column = |page: &mut u32, column: &mut u32, columns: u32| {
            *column += 1;
            if *column >= columns {
                *column = 0;
                *page += 1;
            }
        };
        for (pi, para) in section.paragraphs.iter().enumerate() {
            let segs = &layout.segments[pi];
            let forced = para.header.page_break_before;
            let reset = match (prev, segs.first()) {
                (Some(a), Some(b)) => is_page_reset(&a, b),
                _ => false,
            };
            // A new layout starts below the old one's columns, so lines
            // that restart there are on a new page.
            let new_columns = crate::hwpx::columns::last_count(para);
            if started && (forced || (reset && (pi == 0 || new_columns.is_some()))) {
                page += 1;
                column = 0;
            } else if started && (reset || para.header.column_break_before()) {
                next_column(&mut page, &mut column, columns);
            }
            if let Some(n) = new_columns {
                columns = n;
                column = 0;
            }
            let mut first = page;
            for w in segs.windows(2) {
                if is_page_reset(&w[0], &w[1]) {
                    next_column(&mut page, &mut column, columns);
                }
            }
            if let Some(last) = segs.last() {
                prev = Some(*last);
            }
            if !segs.is_empty() || !para.text.is_empty() || !para.controls.is_empty() {
                started = true;
            }

            for c in &para.controls {
                let ControlKind::Table(t) = &c.kind else { continue };
                let splits = layout.table_splits.get(table_idx).copied().unwrap_or(t.attribute & 0b11 != 0);
                table_idx += 1;
                let Some(anchor) = segs.first() else { continue };
                let (extra, end_y, moved) = table_extra_pages(t, anchor, body_h, splits);
                // The table didn't fit under its anchor and starts on the
                // next page; a paragraph that is only the table starts
                // there too.
                if moved && first == page && is_blank(&para.text) {
                    first += 1;
                }
                if extra > 0 {
                    page += extra;
                    // The anchor line's vertpos belongs to the table's
                    // first page; what follows is measured on its last,
                    // below the table's end. A line restarting well
                    // above that end (e.g. at 0) opened yet another page.
                    prev = Some(LineSegment {
                        vertical_position_hwpu: (end_y / 2) as i32,
                        ..LineSegment::default()
                    });
                }
            }
            pages.push(ParaPages { first, last: page });
        }
        sections.push(pages);
    }
    Some(PageMap { sections, total: page })
}

const LINE_FIRST_SEGMENT: u32 = 1 << 17;
const LINE_LAST_SEGMENT: u32 = 1 << 18;

/// `b` follows `a` in reading order; did layout move to a new page (or
/// column) between them? `vertpos` only grows within a page. Equal
/// positions are a reset only between whole distinct lines — several
/// segments of one line (text flowing around an object) share it.
fn is_page_reset(a: &LineSegment, b: &LineSegment) -> bool {
    b.vertical_position_hwpu < a.vertical_position_hwpu
        || (b.vertical_position_hwpu == a.vertical_position_hwpu
            && a.line_height_hwpu > 0
            && a.tag & LINE_LAST_SEGMENT != 0
            && b.tag & LINE_FIRST_SEGMENT != 0)
}

/// Pages a table adds beyond the one its anchor line is on, where
/// (vertpos) it ends on its last page, and whether its first row was
/// already pushed off the anchor's page.
///
/// Rows are stacked onto the page body from the anchor's position. A
/// row Hancom split *inside* its cells is exact: each cell's own line
/// cache restarts its `vertpos` on every page it continues onto, so
/// the resets count the breaks. Rows pushed whole onto the next page
/// leave no trace and are found by height alone.
fn table_extra_pages(
    t: &TableControl,
    anchor: &LineSegment,
    body_h: i64,
    splits: bool,
) -> (u32, i64, bool) {
    let cells: Vec<CellLayout> = t.cells.iter().map(cell_layout).collect();
    let rows = row_heights(t, &cells);
    let table_h: i64 = rows.iter().sum();
    let any_resets = cells.iter().any(|c| c.resets > 0);
    // Treat-as-char tables are the anchor line itself (line height =
    // table height) and never split; a no-split table moves whole.
    let inline = i64::from(anchor.line_height_hwpu) * 10 >= table_h * 9;
    if table_h == 0 || body_h <= 0 || (!any_resets && (inline || !splits)) {
        return (0, 0, false);
    }
    let mut y = i64::from(anchor.vertical_position_hwpu.max(0));
    let mut extra = 0u32;
    let mut moved = false;
    for (r, &h) in rows.iter().enumerate() {
        let split = t
            .cells
            .iter()
            .zip(&cells)
            .filter(|(c, l)| usize::from(c.row) == r && l.resets > 0)
            .map(|(_, l)| (l.resets, l.tail))
            .max();
        if let Some((resets, tail)) = split {
            extra += resets;
            y = tail;
            continue;
        }
        if y > 0 && y + h > body_h {
            extra += 1;
            moved |= r == 0;
            y = 0;
        }
        y += h;
        while y > body_h {
            extra += 1;
            y -= body_h;
        }
    }
    (extra, y, moved)
}

fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || c == '\u{FFFC}')
}

struct CellLayout {
    /// Page restarts inside the cell's own line cache.
    resets: u32,
    /// Content height on the cell's last page, padding included.
    tail: i64,
}

fn cell_layout(cell: &TableCell) -> CellLayout {
    let pad = i64::from(cell.padding_hwpu[2]) + i64::from(cell.padding_hwpu[3]);
    let mut resets = 0;
    let mut bottom = 0i64;
    let mut prev: Option<&LineSegment> = None;
    for s in cell.paragraphs.iter().flat_map(|p| &p.line_segments) {
        if prev.is_some_and(|a| is_page_reset(a, s)) {
            resets += 1;
            bottom = 0;
        }
        bottom = bottom.max(i64::from(s.vertical_position_hwpu) + i64::from(s.line_height_hwpu));
        prev = Some(s);
    }
    CellLayout { resets, tail: if bottom > 0 { bottom + pad } else { 0 } }
}

/// Height of each row: the tallest single-row cell, by stored size or
/// laid-out content (wrapper tables store only a minimum). A spanning
/// cell taller than the rows it covers adds the difference evenly.
fn row_heights(t: &TableControl, cells: &[CellLayout]) -> Vec<i64> {
    let n = t
        .cells
        .iter()
        .map(|c| usize::from(c.row) + usize::from(c.row_span.max(1)))
        .max()
        .unwrap_or(0)
        .max(usize::from(t.rows));
    let height = |c: &TableCell, l: &CellLayout| i64::from(c.height_hwpu).max(l.tail);
    let mut rows = vec![0i64; n];
    for (c, l) in t.cells.iter().zip(cells).filter(|(c, _)| c.row_span <= 1) {
        let r = usize::from(c.row);
        rows[r] = rows[r].max(height(c, l));
    }
    for (c, l) in t.cells.iter().zip(cells).filter(|(c, _)| c.row_span > 1) {
        let span = usize::from(c.row_span);
        let r0 = usize::from(c.row);
        let covered: i64 = rows[r0..r0 + span].iter().sum();
        let missing = height(c, l) - covered;
        if missing <= 0 {
            continue;
        }
        // Prefer rows nothing else measured; otherwise the span is
        // taller than its rows' own cells and stretches all of them.
        let mut grow: Vec<usize> = (r0..r0 + span).filter(|&r| rows[r] == 0).collect();
        if grow.is_empty() {
            grow = (r0..r0 + span).collect();
        }
        let share = missing / grow.len() as i64;
        for r in grow {
            rows[r] += share;
        }
    }
    rows
}

struct SectionLayout {
    /// Line segments per top-level paragraph (parallel to `paragraphs`).
    segments: Vec<Vec<LineSegment>>,
    /// HWPX only: split mode of each top-level table in document order
    /// (`pageBreak` ≠ `NONE`). HWP5 reads `TableControl::attribute`.
    table_splits: Vec<bool>,
    /// Page body height (paper − margins − header − footer), HWPUNIT.
    body_height: i64,
}

fn section_layout(section: &Section) -> SectionLayout {
    let mut segments: Vec<Vec<LineSegment>> =
        section.paragraphs.iter().map(|p| p.line_segments.clone()).collect();
    let mut table_splits = Vec::new();
    let mut body_height = None;

    // HWPX: the reader keeps line layout only in the verbatim section
    // XML, so read it from there.
    if let Some(xml) = section.stream_bytes.as_deref().filter(|b| looks_like_xml(b)) {
        if let Some(scan) = scan_hwpx_section(xml) {
            if scan.segments.len() == segments.len() {
                for (dst, src) in segments.iter_mut().zip(scan.segments) {
                    if dst.is_empty() {
                        *dst = src;
                    }
                }
                table_splits = scan.table_splits;
            }
            body_height = scan.body_height;
        }
    }
    if body_height.is_none() {
        body_height = section.sec_pr_xml.as_deref().and_then(|x| scan_hwpx_section(x.as_bytes())?.body_height);
    }
    let body_height = body_height.or_else(|| hwp_body_height(section)).unwrap_or_else(|| {
        let p = &section.properties;
        i64::from(p.page_height_hwpu) - i64::from(p.margins_hwpu[0]) - i64::from(p.margins_hwpu[2])
    });
    // Sanity: the page body is at least as tall as the lowest line laid
    // out on it (catches a misread orientation).
    let lowest = segments
        .iter()
        .flatten()
        .map(|s| i64::from(s.vertical_position_hwpu) + i64::from(s.line_height_hwpu))
        .max()
        .unwrap_or(0);
    SectionLayout { segments, table_splits, body_height: body_height.max(lowest) }
}

fn looks_like_xml(bytes: &[u8]) -> bool {
    bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
}

const PAGE_DEF: u16 = 0x0049;

/// HWP5 `PAGE_DEF`: paper w/h, margins L R T B, header, footer, gutter,
/// attribute (bit 0 = landscape). The IR's `SectionProperties` drops
/// header/footer, so re-read the verbatim record.
fn hwp_body_height(section: &Section) -> Option<i64> {
    let rec = section
        .raw_records
        .iter()
        .chain(section.paragraphs.first().into_iter().flat_map(|p| p.raw_records.iter()))
        .find(|r| r.tag == PAGE_DEF && r.data.len() >= 40)?;
    let u = |i: usize| i64::from(u32::from_le_bytes(rec.data[i..i + 4].try_into().unwrap()));
    let landscape = u(36) & 1 != 0;
    let paper_h = if landscape { u(0) } else { u(4) };
    Some(paper_h - u(16) - u(20) - u(24) - u(28))
}

struct HwpxScan {
    segments: Vec<Vec<LineSegment>>,
    table_splits: Vec<bool>,
    body_height: Option<i64>,
}

/// One pass over a section XML collecting what `section_xml` discards:
/// top-level paragraphs' `<hp:lineseg>`s, top-level tables' `pageBreak`,
/// and the page geometry (`<hp:pagePr>` + `<hp:margin>`).
fn scan_hwpx_section(xml: &[u8]) -> Option<HwpxScan> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut p_depth = 0usize;
    let mut segments: Vec<Vec<LineSegment>> = Vec::new();
    let mut table_splits = Vec::new();
    let (mut paper, mut landscape, mut margin) = (None::<(i64, i64)>, false, None::<[i64; 4]>);

    loop {
        let event = reader.read_event_into(&mut buf).ok()?;
        let (e, empty) = match &event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                if e.local_name().as_ref() == b"p" {
                    p_depth = p_depth.saturating_sub(1);
                }
                buf.clear();
                continue;
            }
            Event::Eof => break,
            _ => {
                buf.clear();
                continue;
            }
        };
        let attr = |name: &[u8]| -> Option<String> {
            e.attributes()
                .flatten()
                .find(|a| a.key.local_name().as_ref() == name)
                .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
        };
        let num = |name: &[u8]| -> i64 { attr(name).and_then(|v| v.parse().ok()).unwrap_or(0) };
        match e.local_name().as_ref() {
            b"p" => {
                if p_depth == 0 {
                    segments.push(Vec::new());
                }
                if !empty {
                    p_depth += 1;
                }
            }
            b"lineseg" if p_depth == 1 => {
                if let Some(cur) = segments.last_mut() {
                    cur.push(LineSegment {
                        text_start: num(b"textpos") as u32,
                        vertical_position_hwpu: num(b"vertpos") as i32,
                        line_height_hwpu: num(b"vertsize") as i32,
                        text_height_hwpu: num(b"textheight") as i32,
                        baseline_distance_hwpu: num(b"baseline") as i32,
                        line_spacing_hwpu: num(b"spacing") as i32,
                        start_x_hwpu: num(b"horzpos") as i32,
                        width_hwpu: num(b"horzsize") as i32,
                        tag: num(b"flags") as u32,
                    });
                }
            }
            b"tbl" if p_depth == 1 => {
                table_splits.push(attr(b"pageBreak").map_or(true, |v| v != "NONE"));
            }
            b"pagePr" => {
                paper = Some((num(b"width"), num(b"height")));
                // Hancom writes portrait A4 as `landscape="WIDELY"`.
                landscape = attr(b"landscape").as_deref() == Some("NARROWLY");
            }
            b"margin" if margin.is_none() && paper.is_some() => {
                margin = Some([num(b"top"), num(b"bottom"), num(b"header"), num(b"footer")]);
            }
            _ => {}
        }
        buf.clear();
    }

    let body_height = paper.zip(margin).map(|((w, h), m)| {
        let paper_h = if landscape { w } else { h };
        paper_h - m.iter().sum::<i64>()
    });
    Some(HwpxScan { segments, table_splits, body_height })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hwp_transpiler_core::ir::Paragraph;

    fn seg(vertpos: i32, height: i32) -> LineSegment {
        LineSegment {
            vertical_position_hwpu: vertpos,
            line_height_hwpu: height,
            tag: LINE_FIRST_SEGMENT | LINE_LAST_SEGMENT,
            ..LineSegment::default()
        }
    }

    fn para(segs: &[(i32, i32)]) -> Paragraph {
        Paragraph {
            text: "x".into(),
            line_segments: segs.iter().map(|&(v, h)| seg(v, h)).collect(),
            ..Paragraph::default()
        }
    }

    fn doc(paragraphs: Vec<Paragraph>) -> IrDocument {
        let mut d = IrDocument::default();
        let mut s = Section { paragraphs, ..Section::default() };
        s.properties.page_height_hwpu = 10_000;
        d.sections.push(s);
        d
    }

    fn firsts(m: &PageMap) -> Vec<u32> {
        m.sections[0].iter().map(|p| p.first).collect()
    }

    #[test]
    fn vertpos_reset_starts_a_page() {
        let m = page_map(&doc(vec![para(&[(0, 100)]), para(&[(500, 100)]), para(&[(0, 100)])])).unwrap();
        assert_eq!(firsts(&m), [1, 1, 2]);
        assert_eq!(m.total, 2);
    }

    #[test]
    fn page_break_inside_a_paragraph_counts() {
        let m = page_map(&doc(vec![para(&[(0, 100), (9_000, 100), (0, 100)]), para(&[(200, 100)])])).unwrap();
        assert_eq!(m.sections[0][0], ParaPages { first: 1, last: 2 });
        assert_eq!(m.sections[0][1].first, 2);
    }

    #[test]
    fn forced_break_on_first_paragraph_is_not_a_page() {
        let mut first = para(&[(0, 100)]);
        first.header.page_break_before = true;
        let mut second = para(&[(0, 100)]);
        second.header.page_break_before = true;
        let m = page_map(&doc(vec![first, second])).unwrap();
        assert_eq!(firsts(&m), [1, 2]);
    }

    #[test]
    fn segments_of_one_line_share_vertpos_without_a_reset() {
        let mut left = seg(300, 100);
        left.tag = LINE_FIRST_SEGMENT;
        let mut right = seg(300, 100);
        right.tag = LINE_LAST_SEGMENT;
        assert!(!is_page_reset(&left, &right));
        assert!(is_page_reset(&seg(300, 100), &seg(300, 100)));
    }

    #[test]
    fn long_table_adds_pages() {
        let cells = (0..5u16)
            .map(|r| TableCell { row: r, row_span: 1, col_span: 1, height_hwpu: 4_000, ..TableCell::default() })
            .collect();
        let table = TableControl { rows: 5, cols: 1, attribute: 1, cells, ..TableControl::default() };
        let mut anchor = para(&[(1_000, 100)]);
        anchor.controls.push(hwp_transpiler_core::ir::Control {
            kind: ControlKind::Table(table),
            caption_text: None,
        });
        // body 10_000: rows at y=1000 → [1000..5000, 5000..9000] page 1,
        // [0..4000, 4000..8000] page 2, [0..4000] page 3.
        let m = page_map(&doc(vec![anchor, para(&[(4_100, 100)])])).unwrap();
        assert_eq!(m.sections[0][0], ParaPages { first: 1, last: 3 });
        assert_eq!(m.sections[0][1].first, 3);
        assert_eq!(m.total, 3);
    }

    #[test]
    fn no_layout_cache_means_no_numbers() {
        assert_eq!(page_map(&doc(vec![para(&[])])), None);
    }

    #[test]
    fn markers_announce_new_pages_and_spans() {
        let d = doc(vec![
            para(&[(0, 100)]),
            para(&[(200, 100)]),
            para(&[(0, 100)]),
            para(&[(200, 100)]),
        ]);
        let mut pm = PageMarkers::new(&d, true);
        let mut out = String::new();
        // Paragraph 2 opens page 2 but emits nothing → 3 carries it.
        for (i, text) in ["a\n", "b\n", "", "c\n"].iter().enumerate() {
            let start = out.len();
            out.push_str(text);
            pm.mark_paragraph(0, i, &mut out, start);
        }
        assert_eq!(out, "<!-- 쪽 1/2 -->\n\na\nb\n<!-- 쪽 2/2 -->\n\nc\n");
        let mut off = String::from("x");
        PageMarkers::new(&d, false).mark_paragraph(0, 2, &mut off, 0);
        assert_eq!(off, "x");
    }
}
