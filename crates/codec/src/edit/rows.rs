//! Putting rows into tables and taking them out.
//!
//! A new row is a twin of the one it goes next to: the same cells with
//! the same looks, and every merged cell that reaches into that row grows
//! by one. Rows keep the ids they were read with; new ones are `n1`, `n2`
//! and so on. So the ids in a list of edits stay good whatever the edits
//! before them did.

use hwp_transpiler_core::ir::{ControlKind, IrDocument};

use super::apply::{applied, chars, locate_all, printable, Outcome};
use super::change::Run;
use super::{attr, opens, view, Change, Node, Para, Session};

const LEFT_RIGHT_TOP_BOTTOM: [&str; 4] = ["leftBorder", "rightBorder", "topBorder", "bottomBorder"];
const TOP: usize = 2;
const BOTTOM: usize = 3;

/// What the document's tables look like, as far as rows need it.
#[derive(Default)]
pub(super) struct Looks {
    /// Border fills by id: the four lines, and all else.
    fills: Vec<Option<([String; 4], String)>>,
    /// The XML behind a table's `xml=`, where that gives a look to a
    /// block of cells at once.
    zones: std::collections::HashMap<String, String>,
}

impl Looks {
    pub(super) fn of(doc: &IrDocument) -> Self {
        let mut looks = Self::default();
        let xml = match doc.unknown_streams.get("Contents/header.xml") {
            Some(header) => String::from_utf8_lossy(header).into_owned(),
            None => {
                let mut out = Vec::new();
                for (id, fill) in doc.doc_info.border_fills.iter().enumerate().skip(1) {
                    crate::hwpx::header_rewriter::emit_new_border_fill(id as u32, fill, &mut out);
                }
                String::from_utf8_lossy(&out).into_owned()
            }
        };
        for block in xml.split("<hh:borderFill ").skip(1) {
            let Some((block, _)) = block.split_once("</hh:borderFill>") else { continue };
            let Some((id, mut rest)) = block
                .split_once("id=\"")
                .and_then(|(before, r)| r.split_once('"').map(|(id, after)| (id, format!("{before}{after}"))))
            else {
                continue;
            };
            let Ok(id) = id.parse::<usize>() else { continue };
            let sides = LEFT_RIGHT_TOP_BOTTOM.map(|name| {
                let Some(from) = rest.find(&format!("<hh:{name} ")) else { return String::new() };
                let Some(len) = rest[from..].find("/>") else { return String::new() };
                let line = rest[from..from + len].split_once(' ').map_or("", |x| x.1).trim().to_string();
                rest.replace_range(from..from + len + 2, "");
                line
            });
            if looks.fills.len() <= id {
                looks.fills.resize(id + 1, None);
            }
            looks.fills[id] = Some((sides, rest));
        }
        for section in &doc.sections {
            crate::inline_objects::walk(&section.paragraphs, &mut |p| {
                for c in &p.controls {
                    let ControlKind::Table(t) = &c.kind else { continue };
                    let xml = crate::xml_parts::join(&t.extra_xml);
                    if xml.contains(ZONE) {
                        looks.zones.insert(crate::xml_parts::key(&xml), xml);
                    }
                }
            });
        }
        looks
    }

    fn line(&self, fill: u32, side: usize) -> Option<&str> {
        Some(&self.fills.get(fill as usize)?.as_ref()?.0[side])
    }

    /// The fill like `fill`, but with that line on that side.
    fn with(&self, fill: u32, side: usize, line: &str) -> Option<u32> {
        let mut want = self.fills.get(fill as usize)?.clone()?;
        if want.0[side] == line {
            return Some(fill);
        }
        want.0[side] = line.to_string();
        self.fills.iter().position(|f| f.as_ref() == Some(&want)).map(|i| i as u32)
    }
}

const ZONE: &str = "<hp:cellzone ";

/// The zones after `row` went, or got one more next to it. The new row
/// looks like that one, so it is in the same zones.
fn shifted(xml: &str, row: u32, more: bool) -> String {
    let mut pieces = xml.split(ZONE);
    let mut out = pieces.next().unwrap_or("").to_string();
    for piece in pieces {
        let Some((zone, rest)) = piece.split_once("/>") else {
            out.push_str(&format!("{ZONE}{piece}"));
            continue;
        };
        let place = |name: &str| {
            let from = zone.find(&format!("{name}=\""))? + name.len() + 2;
            let to = from + zone[from..].find('"')?;
            Some((from..to, zone[from..to].parse::<u32>().ok()?))
        };
        let (Some((from, start)), Some((to, end))) = (place("startRowAddr"), place("endRowAddr")) else {
            out.push_str(&format!("{ZONE}{piece}"));
            continue;
        };
        let moved = |at: u32| if more { at + 1 } else { at - 1 };
        let start = if start > row { moved(start) } else { start };
        if end >= row && !more && end == start && start == row {
            out.push_str(rest);
            continue;
        }
        let end = if end >= row { moved(end) } else { end };
        let mut zone = zone.to_string();
        let mut set = [(from, start), (to, end)];
        set.sort_by_key(|(at, _)| std::cmp::Reverse(at.start));
        for (at, value) in set {
            zone.replace_range(at, &value.to_string());
        }
        out.push_str(&format!("{ZONE}{zone}/>{rest}"));
    }
    out.replace("<hp:cellzoneList></hp:cellzoneList>", "")
}

/// How much a border line stands out.
fn weight(line: &str) -> f32 {
    let get = |name: &str| line.split_once(&format!("{name}=\"")).and_then(|x| x.1.split('"').next()).unwrap_or("");
    match get("type") {
        "" | "NONE" => 0.0,
        kind => {
            let width: f32 = get("width").trim_end_matches("mm").trim().parse().unwrap_or(0.1);
            // Double and wavy lines mark an edge at any width.
            if matches!(kind, "SOLID" | "DOT" | "DASH" | "DASH_DOT" | "DASH_DOT_DOT" | "LONG_DASH") { width } else { width + 1.0 }
        }
    }
}

/// A `CELL[…]` line with all that is in the cell.
struct Cell {
    nodes: Vec<Node>,
    row: u32,
    col: u32,
    rows: u32,
    cols: u32,
}

impl Cell {
    fn line(&self) -> &str {
        match &self.nodes[0] {
            Node::Raw(l) => l,
            _ => "",
        }
    }

    fn path(&self) -> &str {
        attr(self.line(), "id").map_or("", |v| v.strip_prefix("cell-").unwrap_or(v))
    }

    fn number(&self, name: &str) -> Option<u32> {
        attr(self.line(), name)?.parse().ok()
    }

    fn set(&mut self, name: &str, value: u32) {
        if let Node::Raw(l) = &mut self.nodes[0] {
            set_attr(l, name, Some(&value.to_string()));
        }
    }

    fn covers(&self, row: u32) -> bool {
        (self.row..self.row + self.rows).contains(&row)
    }

    fn paras(&self) -> impl Iterator<Item = &Para> {
        self.nodes.iter().filter_map(|n| match n {
            Node::Para(p) => Some(p),
            _ => None,
        })
    }

    fn text(&self) -> String {
        self.paras().map(|p| view::plain(&p.text)).collect::<Vec<_>>().join("⏎")
    }

    /// One row more or less.
    fn stretch(&mut self, height: Option<u32>, more: bool) {
        self.rows = if more { self.rows + 1 } else { self.rows - 1 };
        self.set("rowspan", self.rows);
        if let (Some(h), Some(now)) = (height, self.number("height")) {
            self.set("height", if more { now + h } else { now.saturating_sub(h).max(1) });
        }
    }
}

/// A table taken out of the document's lines.
struct Table {
    at: usize,
    path: String,
    /// Lines before the first cell.
    head: Vec<Node>,
    cells: Vec<Cell>,
    rows: u32,
}

/// Where a row is, before anything is taken apart.
struct Place {
    at: usize,
    path: String,
    label: String,
    /// Whether the id named a cell of the row.
    cell: Option<String>,
}

impl Session {
    pub(super) fn insert_row(&mut self, id: &str, after: bool, texts: Option<&[String]>) -> Outcome {
        let place = self.row_place(id)?;
        let texts: Option<Vec<Vec<String>>> = match texts {
            Some(list) => Some(list.iter().map(|t| cell_text(t)).collect::<Result<_, String>>()?),
            None => None,
        };
        let mut table = self.take(&place)?;
        let done = self.insert_in(&mut table, &place, after, texts);
        self.put(table);
        done
    }

    fn insert_in(
        &mut self,
        table: &mut Table,
        place: &Place,
        after: bool,
        texts: Option<Vec<Vec<String>>>,
    ) -> Outcome {
        let row = self.row_of(table, place)?;
        let at = if after { row + 1 } else { row };
        let own: Vec<usize> = (0..table.cells.len())
            .filter(|i| table.cells[*i].row == row && table.cells[*i].rows == 1)
            .collect();
        if own.is_empty() {
            return Err("이 행의 칸이 모두 위아래로 병합되어 있어 옆에 행을 넣을 수 없습니다".into());
        }
        let texts = texts.unwrap_or_else(|| vec![vec![String::new()]; own.len()]);
        if texts.len() != own.len() {
            let list: Vec<String> = own
                .iter()
                .map(|i| format!("{}: {}", self.label(&table.cells[*i], &table.path), table.cells[*i].text()))
                .collect();
            return Err(format!(
                "cells에 {}개를 적었지만 이 행에서 채울 칸은 {}개입니다. 다음 칸에 맞춰 적으세요: {}",
                texts.len(),
                own.len(),
                list.join(" | ")
            ));
        }
        let like = own
            .iter()
            .find_map(|i| table.cells[*i].paras().next())
            .ok_or("이 행에는 글을 넣을 칸이 없습니다")?;
        let fallback = (copied(like), like.runs[0].shape);

        self.new_rows += 1;
        let label = format!("n{}", self.new_rows);
        let row_id = format!("{}-{label}", table.path);
        let height = own.iter().filter_map(|i| table.cells[*i].number("height")).min();
        let mut fresh = Vec::new();
        let mut blank_fills = Vec::new();
        for (i, texts) in own.iter().zip(texts) {
            let cell = &mut table.cells[*i];
            let path = format!("{row_id}c{}", cell.col);
            let (attrs, shape) = cell
                .paras()
                .find(|p| !p.text.trim().is_empty())
                .or_else(|| cell.paras().next())
                .map_or_else(|| fallback.clone(), |p| (copied(p), p.main_shape()));
            let fill = cell.number("border_fill");
            if cell.text().trim().is_empty() {
                blank_fills.extend(fill.and_then(|f| self.looks.fills.get(f as usize)?.as_ref()).map(|f| f.1.clone()));
            }
            let mut line = cell.line().to_string();
            set_attr(&mut line, "id", Some(&format!("cell-{path}")));
            set_attr(&mut line, "row", Some(&at.to_string()));
            // Programs fill a cell in by its name; there is one of each.
            set_attr(&mut line, "name", None);
            let mut nodes = vec![Node::Raw(line)];
            for (k, text) in texts.into_iter().enumerate() {
                let id = format!("{path}-p{k}");
                let mut attrs = attrs.clone();
                attrs.insert(0, (String::new(), format!("par-{id}")));
                nodes.push(Node::Para(Para {
                    id,
                    within: path.clone(),
                    top: false,
                    attrs,
                    text,
                    runs: vec![Run::new(0, shape)],
                    ctrls: Vec::new(),
                    raw: None,
                    was: None,
                    new: true,
                }));
            }
            let mut twin = Cell { nodes, row: at, col: cell.col, rows: 1, cols: cell.cols };
            // Between the two goes the lighter of the row's lines: the
            // heavier one is an edge, and stays outside.
            if let Some(fill) = fill {
                let line = |side| self.looks.line(fill, side);
                if let (Some(top), Some(bottom)) = (line(TOP), line(BOTTOM)) {
                    let inner = if weight(top) <= weight(bottom) { top } else { bottom };
                    let (upper, lower) = if after { (&mut *cell, &mut twin) } else { (&mut twin, &mut *cell) };
                    if let Some(f) = self.looks.with(fill, BOTTOM, inner) {
                        upper.set("border_fill", f);
                    }
                    if let Some(f) = self.looks.with(fill, TOP, inner) {
                        lower.set("border_fill", f);
                    }
                }
            }
            fresh.push(twin);
        }
        for c in &mut table.cells {
            if c.rows > 1 && c.covers(row) {
                c.stretch(height, true);
                if c.row == row && !after {
                    // It starts in the new row now.
                    self.moved.insert(c.path().to_string());
                }
            } else if c.row >= at {
                c.row += 1;
                c.set("row", c.row);
            }
        }
        let text = fresh
            .iter()
            .map(|c| format!("{}: {}", self.label(c, &table.path), c.text()))
            .collect::<Vec<_>>()
            .join(" | ");
        table.cells.extend(fresh);
        table.rows += 1;
        self.resize(table, height, true);
        self.shift_zones(table.at, row, true);

        blank_fills.sort();
        blank_fills.dedup();
        let mut done = applied(row_id, text);
        if blank_fills.len() > 1 {
            done.note = Some(format!(
                "{}행은 빈칸마다 배경이 다르고(일정 막대 등), 새 행에도 똑같이 복사했습니다. 배경은 한글에서 고쳐야 합니다",
                place.label
            ));
        }
        Ok(vec![done])
    }

    pub(super) fn delete_row(&mut self, id: &str, old: &str) -> Outcome {
        let place = self.row_place(id)?;
        let mut table = self.take(&place)?;
        let done = self.delete_in(&mut table, &place, old);
        self.put(table);
        done
    }

    fn delete_in(&mut self, table: &mut Table, place: &Place, old: &str) -> Outcome {
        let row = self.row_of(table, place)?;
        let own = |c: &Cell| c.row == row && c.rows == 1;
        if !table.cells.iter().any(own) {
            return Err("이 행의 칸이 모두 위아래로 병합되어 있어 지울 수 없습니다".into());
        }
        if table.rows == 1 {
            return Err("하나뿐인 행은 지울 수 없습니다".into());
        }
        for c in table.cells.iter().filter(|c| own(c)) {
            let object = c.nodes[1..].iter().any(|n| match n {
                Node::Raw(l) => !l.trim().is_empty() && !l.starts_with("<!--"),
                Node::Equation(_) => true,
                Node::Para(_) => false,
            });
            if object || c.paras().any(|p| !p.ctrls.is_empty()) {
                return Err(format!(
                    "{} 칸에 표, 그림, 수식, 필드 같은 것이 들어 있어 행을 지울 수 없습니다",
                    self.label(c, &table.path)
                ));
            }
        }
        let old = chars(&view::typed(old).0);
        let texts: Vec<Vec<char>> =
            table.cells.iter().filter(|c| own(c)).flat_map(Cell::paras).map(|p| chars(&p.text)).collect();
        let blank = texts.iter().all(|t| t.iter().all(|c| c.is_whitespace()));
        let now: Vec<String> = table.cells.iter().filter(|c| own(c)).map(Cell::text).collect();
        let now = now.join(" | ");
        // The row as it is shown will do, too.
        let there = |t: &[char]| !locate_all(t, &old).0.is_empty();
        if old.is_empty() != blank || !blank && !texts.iter().any(|t| there(t)) && !there(&chars(&view::typed(&now).0)) {
            return Err(format!("old가 이 행의 글과 다릅니다. 이 행의 글: {now}"));
        }

        let cells = std::mem::take(&mut table.cells);
        let (gone, mut left): (Vec<Cell>, Vec<Cell>) = cells.into_iter().partition(own);
        let height = gone.iter().filter_map(|c| c.number("height")).min();
        // The table's edge stays as it was.
        let last = row + 1 == table.rows;
        if last || row == 0 {
            let side = if last { BOTTOM } else { TOP };
            for c in &mut left {
                let next = if last { c.row + c.rows == row } else { c.row == 1 };
                let edge = gone.iter().find(|g| (g.col..g.col + g.cols).contains(&c.col));
                let line = edge.filter(|_| next).and_then(|g| self.looks.line(g.number("border_fill")?, side));
                if let (Some(line), Some(fill)) = (line, c.number("border_fill")) {
                    if let Some(f) = self.looks.with(fill, side, line) {
                        c.set("border_fill", f);
                    }
                }
            }
        }
        for c in &mut left {
            if c.covers(row) {
                c.stretch(height, false);
                if c.row == row {
                    // It starts in the row below now.
                    self.moved.insert(c.path().to_string());
                }
            } else if c.row > row {
                c.row -= 1;
                c.set("row", c.row);
            }
        }
        table.cells = left;
        table.rows -= 1;
        self.resize(table, height, false);
        self.shift_zones(table.at, row, false);

        let row_id = format!("{}-{}", table.path, place.label);
        if !place.label.starts_with('n') {
            let before = gone.iter().map(|c| {
                let texts = c.paras().filter(|p| !p.new);
                texts.map(|p| view::plain(p.was.as_ref().map_or(&p.text, |w| &w.text))).collect::<Vec<_>>().join("⏎")
            });
            let before = before.collect::<Vec<_>>().join(" | ");
            self.deleted.push(Change { kind: "delete_row", id: row_id.clone(), before, after: String::new() });
        }
        Ok(vec![applied(row_id, String::new())])
    }

    /// The table and the row an id is about.
    fn row_place(&self, id: &str) -> Result<Place, String> {
        let id = id.trim().trim_start_matches('[').trim_end_matches(']');
        let id = ["표 ", "tbl-", "cell-", "par-"].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id).trim();
        let mut best: Option<(usize, &str, &str)> = None;
        for (i, n) in self.nodes.iter().enumerate() {
            let Node::Raw(l) = n else { continue };
            let Some(path) = l.strip_prefix("TABLE[").and_then(|_| attr(l, "id")) else { continue };
            let path = path.strip_prefix("tbl-").unwrap_or(path);
            if path == id {
                return Err(format!("행 번호까지 적어야 합니다. 예: {id}-r1"));
            }
            let Some(rest) = id.strip_prefix(path).and_then(|r| r.strip_prefix('-')) else { continue };
            // A nested table's id starts with that of the one around it.
            if best.is_none_or(|b| path.len() > b.1.len()) {
                best = Some((i, path, rest));
            }
        }
        let wrong = || format!("{id}번 행이 없습니다. 표 번호 뒤에 행을 붙여 s0-p4-c0-r2처럼 적으세요");
        let (at, path, rest) = best.ok_or_else(wrong)?;
        let first = rest.split('-').next().unwrap_or("");
        let (label, col) = match first.split_once('c') {
            Some((label, _)) => (label, Some(format!("{path}-{first}"))),
            None => (first, None),
        };
        let digits = label.strip_prefix(['r', 'n']).ok_or_else(wrong)?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(wrong());
        }
        Ok(Place { at, path: path.to_string(), label: label.to_string(), cell: col })
    }

    /// The row's number now.
    fn row_of(&self, table: &Table, place: &Place) -> Result<u32, String> {
        let mut grid = std::collections::HashSet::new();
        let cols = table.cells.iter().map(|c| c.col + c.cols).max().unwrap_or(0);
        let area: u64 = table.cells.iter().map(|c| u64::from(c.rows) * u64::from(c.cols)).sum();
        let whole = area == u64::from(table.rows) * u64::from(cols)
            && table.cells.iter().all(|c| {
                (c.row..c.row + c.rows).all(|r| (c.col..c.col + c.cols).all(|k| grid.insert((r, k))))
            });
        if !whole {
            return Err("칸이 겹치거나 빠진 표라서 행을 넣거나 지울 수 없습니다".into());
        }
        if let Some(c) = place.cell.as_ref().and_then(|p| table.cells.iter().find(|c| c.path() == p)) {
            if c.rows > 1 {
                let first = table.cells.iter().find(|o| o.row == c.row && !self.moved.contains(o.path()));
                let first = first.and_then(|o| o.path().rsplit_once('c')).map_or("", |x| x.0);
                return Err(format!(
                    "{}행에 걸친 병합 칸입니다. 어느 행인지 {first}처럼 행 번호로 적으세요",
                    c.rows
                ));
            }
            return Ok(c.row);
        }
        let prefix = format!("{}-{}c", place.path, place.label);
        table
            .cells
            .iter()
            .find(|c| c.path().starts_with(&prefix) && !self.moved.contains(c.path()))
            .map(|c| c.row)
            .ok_or_else(|| format!("{}-{}번 행이 없습니다", place.path, place.label))
    }

    /// Looks given to blocks of cells, after a row came or went.
    fn shift_zones(&mut self, table: usize, row: u32, more: bool) {
        let Some(Node::Raw(line)) = self.nodes.get_mut(table) else { return };
        let Some(xml) = attr(line, "xml").and_then(|k| self.looks.zones.get(k)) else { return };
        let xml = shifted(xml, row, more);
        let key = crate::xml_parts::key(&xml);
        set_attr(line, "xml", Some(&key));
        let part = crate::xml_parts::Parts::from([(key.clone(), xml.clone())]);
        crate::export::asset_footer::push_xml_parts(&mut self.assets, &part, false);
        self.looks.zones.insert(key, xml);
    }

    /// Take the table's cells out; `put` puts them back in order.
    fn take(&mut self, place: &Place) -> Result<Table, String> {
        let mut depth = 0;
        let end = (place.at + 1..self.nodes.len()).find(|i| {
            let Node::Raw(l) = &self.nodes[*i] else { return false };
            if opens(l) {
                depth += 1;
            } else if l.starts_with("END ") {
                depth -= 1;
            }
            depth < 0
        });
        let end = end.ok_or("표의 끝을 찾지 못했습니다")?;
        let mut table =
            Table { at: place.at, path: place.path.clone(), head: Vec::new(), cells: Vec::new(), rows: 0 };
        for node in self.nodes.drain(place.at + 1..end) {
            if let Node::Raw(l) = &node {
                if depth_change(l, &mut depth) && l.starts_with("CELL[") {
                    let get = |name, or| attr(l, name).and_then(|v| v.parse().ok()).unwrap_or(or);
                    let (row, col) = (get("row", 0), get("col", 0));
                    let (rows, cols) = (get("rowspan", 1).max(1), get("colspan", 1).max(1));
                    table.rows = table.rows.max(row + rows);
                    table.cells.push(Cell { nodes: vec![node], row, col, rows, cols });
                    continue;
                }
            }
            match table.cells.last_mut() {
                Some(c) => c.nodes.push(node),
                None => table.head.push(node),
            }
        }
        Ok(table)
    }

    fn put(&mut self, mut table: Table) {
        table.cells.sort_by_key(|c| (c.row, c.col));
        let nodes = table.head.into_iter().chain(table.cells.into_iter().flat_map(|c| c.nodes));
        self.nodes.splice(table.at + 1..table.at + 1, nodes);
    }

    /// The table's own record after a row came or went.
    fn resize(&mut self, table: &Table, height: Option<u32>, more: bool) {
        let Some(Node::Raw(line)) = self.nodes.get_mut(table.at) else { return };
        set_attr(line, "rows", Some(&table.rows.to_string()));
        let Some(layout) = attr(line, "layout") else { return };
        let mut parts: Vec<String> = layout.split(':').map(str::to_string).collect();
        if let (Some(h), Some(Ok(now))) = (height, parts.get(4).map(|v| v.parse::<u32>())) {
            parts[4] = if more { now + h } else { now.saturating_sub(h).max(1) }.to_string();
            set_attr(line, "layout", Some(&parts.join(":")));
        }
    }

    /// `r2c1`, or `n1c1` in a new row.
    fn label(&self, cell: &Cell, table: &str) -> String {
        view::cell_label(cell.line(), table)
    }
}

/// The new row a paragraph is in, by the id of its cell.
pub(super) fn new_row(within: &str) -> Option<&str> {
    let (_, cell) = within.rsplit_once('-')?;
    let (row, col) = cell.strip_prefix('n')?.split_once('c')?;
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (number(row) && number(col)).then(|| &within[..within.len() - col.len() - 1])
}

/// Whether a line is the table's own, going by the ones before it.
fn depth_change(line: &str, depth: &mut i32) -> bool {
    // `take` left it at -1, for the table's own end.
    let own = *depth == -1;
    if opens(line) {
        *depth += 1;
    } else if line.starts_with("END ") {
        *depth -= 1;
    }
    own
}

fn copied(p: &Para) -> Vec<(String, String)> {
    ["para_shape", "char_shape", "style"]
        .iter()
        .filter_map(|k| Some((k.to_string(), p.get(k)?.to_string())))
        .collect()
}

/// A cell's paragraphs.
fn cell_text(text: &str) -> Result<Vec<String>, String> {
    let text = text.replace("\r\n", "\n");
    text.trim_matches('\n')
        .split('\n')
        .map(|line| {
            let (line, kinds) = view::typed(line);
            printable(&line)?;
            if !kinds.is_empty() {
                return Err("새 행에는 표, 그림, 수식을 넣을 수 없습니다".into());
            }
            Ok(line)
        })
        .collect()
}

/// Set an attribute of a record, or take it out.
fn set_attr(line: &mut String, name: &str, value: Option<&str>) {
    let Some((from, to)) = line.find('[').zip(line.find(']')) else { return };
    let mut found = false;
    let mut attrs: Vec<String> = Vec::new();
    for a in line[from + 1..to].split(',') {
        if a.split_once('=').is_some_and(|(k, _)| k == name) {
            found = true;
            attrs.extend(value.map(|v| format!("{name}={v}")));
        } else {
            attrs.push(a.to_string());
        }
    }
    if let (false, Some(v)) = (found, value) {
        attrs.push(format!("{name}={v}"));
    }
    line.replace_range(from + 1..to, &attrs.join(","));
}

#[cfg(test)]
mod tests {
    use super::shifted;

    #[test]
    fn zones_go_with_their_rows() {
        let zone = |from: u32, to: u32| {
            format!(r#"<hp:cellzone startRowAddr="{from}" startColAddr="0" endRowAddr="{to}" endColAddr="0" borderFillIDRef="3"/>"#)
        };
        let list = |zones: &[(u32, u32)]| {
            let zones: String = zones.iter().map(|z| zone(z.0, z.1)).collect();
            format!("<a/>\0<hp:cellzoneList>{zones}</hp:cellzoneList>")
        };
        let xml = list(&[(0, 0), (1, 5), (6, 6), (7, 9)]);
        assert_eq!(shifted(&xml, 5, true), list(&[(0, 0), (1, 6), (7, 7), (8, 10)]));
        assert_eq!(shifted(&xml, 6, false), list(&[(0, 0), (1, 5), (6, 8)]));
        assert_eq!(shifted(&list(&[(2, 2)]), 2, false), "<a/>\0");
        assert_eq!(shifted("<a/>", 2, false), "<a/>");
    }
}
