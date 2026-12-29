//! What a language model gets to see of a document: ids and text.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{attr, opens, Equation, Node, Para, Session};
use crate::inline_objects::MARK;

/// Objects in a sentence, by name.
const KINDS: [&str; 4] = ["표", "그림", "수식", "글상자"];
const DEFAULT_LIMIT: usize = 12_000;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadOptions {
    /// Start at this paragraph, table row or table.
    pub from: Option<String>,
    /// Only this page of the source.
    pub page: Option<u32>,
    /// Characters after which to stop, at the end of a line.
    pub limit: Option<usize>,
}

/// A part of the document as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct View {
    pub text: String,
    /// Where to go on reading (`from`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    pub text: String,
}

/// Text with a line break as a visible character.
pub(super) fn plain(text: &str) -> String {
    text.replace('\n', "⏎")
}

/// `r2c1`: what a cell is called in its table. That is where it was when
/// the document was opened, or `n1c1` in the first new row.
pub(super) fn cell_label(line: &str, table: &str) -> String {
    let path = attr(line, "id").map_or("", |v| v.strip_prefix("cell-").unwrap_or(v));
    match path.strip_prefix(table).and_then(|r| r.strip_prefix('-')) {
        Some(label) if !label.is_empty() => label.to_string(),
        _ => format!("r{}c{}", attr(line, "row").unwrap_or("0"), attr(line, "col").unwrap_or("0")),
    }
}

/// Text with its objects by name.
pub(super) fn shown(text: &str, kinds: &[&str]) -> String {
    let mut kinds = kinds.iter();
    let mut out = String::new();
    for c in plain(text).chars() {
        match c {
            MARK => out.push_str(&format!("⟦{}⟧", kinds.next().unwrap_or(&"개체"))),
            c => out.push(c),
        }
    }
    out
}

/// The reverse, with the objects named.
pub(super) fn typed(text: &str) -> (String, Vec<String>) {
    let mut kinds = Vec::new();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let name = KINDS.iter().chain(&["개체"]).find(|k| {
            rest.strip_prefix('⟦').and_then(|r| r.strip_prefix(**k)).is_some_and(|r| r.starts_with('⟧'))
        });
        if let Some(name) = name {
            kinds.push(name.to_string());
            out.push(MARK);
            rest = &rest['⟦'.len_utf8() + name.len() + '⟧'.len_utf8()..];
            continue;
        }
        match c {
            MARK => {
                kinds.push(String::new());
                out.push(c);
            }
            '⏎' => out.push('\n'),
            c => out.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    (out, kinds)
}

/// The records as the nested thing they are.
enum Block<'a> {
    Para(&'a Para, Vec<&'static str>),
    Table { line: &'a str, id: &'a str, cells: Vec<Cell<'a>> },
    Picture(&'a str),
    Equation(&'a Equation),
    Box(Vec<Block<'a>>),
    Caption(Vec<Block<'a>>),
    /// A caption that can't be edited.
    Fixed(&'a str),
    Page(u32, u32),
}

struct Cell<'a> {
    line: &'a str,
    blocks: Vec<Block<'a>>,
}

/// One or a few lines that stay together.
struct Unit {
    /// Ids that lead here.
    ids: Vec<String>,
    page: Option<(u32, u32)>,
    /// The table it is a row of.
    table: Option<String>,
    text: String,
}

#[derive(Default)]
struct Units {
    list: Vec<Unit>,
    page: Option<(u32, u32)>,
}

impl Units {
    fn add(&mut self, ids: Vec<String>, table: Option<&str>, text: String) {
        self.list.push(Unit { ids, page: self.page, table: table.map(str::to_string), text });
    }

    fn blocks(&mut self, blocks: &[Block]) {
        for b in blocks {
            match b {
                Block::Page(from, to) => self.page = Some((*from, *to)),
                Block::Para(p, kinds) if !p.text.is_empty() => {
                    self.add(vec![p.id.clone()], None, format!("[{}] {}", p.id, shown(&p.text, kinds)));
                }
                Block::Para(..) => {}
                Block::Picture(line) => {
                    let get = |name| attr(line, name).unwrap_or("?");
                    let text = format!("(그림 {}, {}×{}mm)", get("bin_id"), get("width_mm"), get("height_mm"));
                    self.add(vec![], None, text);
                }
                Block::Equation(e) => {
                    self.add(vec![e.id.clone()], None, format!("[{}] 수식: {}", e.id, plain(&e.script)));
                }
                Block::Box(inner) => {
                    self.add(vec![], None, "(글상자)".into());
                    self.blocks(inner);
                    self.add(vec![], None, "(글상자 끝)".into());
                }
                Block::Caption(inner) => self.blocks(inner),
                Block::Fixed(text) => self.add(vec![], None, format!("(설명: {text})")),
                Block::Table { line, id, cells } => self.table(line, id, cells),
            }
        }
    }

    fn table(&mut self, line: &str, id: &str, cells: &[Cell]) {
        let get = |name| attr(line, name).unwrap_or("?");
        self.add(vec![id.to_string()], None, format!("[표 {id}] {}행 {}열", get("rows"), get("cols")));
        let mut row: Option<(&str, Vec<String>, Vec<String>)> = None;
        for cell in cells {
            let at = |name| attr(cell.line, name).unwrap_or("0");
            let path = attr(cell.line, "id").map_or("", |v| v.strip_prefix("cell-").unwrap_or(v));
            if row.as_ref().is_some_and(|r| r.0 != at("row")) {
                self.row(id, row.take());
            }
            let (_, ids, texts) = row.get_or_insert((at("row"), Vec::new(), Vec::new()));
            ids.push(path.to_string());
            ids.extend(path.rsplit_once('c').map(|(row, _)| row.to_string()));
            let mut label = cell_label(cell.line, id);
            if (at("rowspan"), at("colspan")) != ("1", "1") {
                label.push_str(&format!("({}×{})", at("rowspan"), at("colspan")));
            }
            let paras: Vec<&Para> = cell
                .blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Para(p, kinds) if kinds.is_empty() => Some(*p),
                    _ => None,
                })
                .collect();
            if paras.len() == cell.blocks.len() && paras.len() <= 3 {
                ids.extend(paras.iter().map(|p| p.id.clone()));
                match paras[..] {
                    [p] => texts.push(format!("{label}: {}", plain(&p.text))),
                    _ => texts.extend(paras.iter().map(|p| {
                        let short = p.id.strip_prefix(path).and_then(|s| s.strip_prefix('-'));
                        match short {
                            Some(s) => format!("{label}-{s}: {}", plain(&p.text)),
                            None => format!("{label} [{}] {}", p.id, plain(&p.text)),
                        }
                    })),
                }
                continue;
            }
            // Too much for a line: like text outside of a table.
            texts.push(format!("{label}: (아래)"));
            self.row(id, row.take());
            self.blocks(&cell.blocks);
            // The rows that follow are of this table, not of one in the cell.
            self.add(vec![], None, format!("(표 {id}의 {label} 끝)"));
        }
        self.row(id, row);
    }

    fn row(&mut self, table: &str, row: Option<(&str, Vec<String>, Vec<String>)>) {
        if let Some((_, ids, texts)) = row {
            self.add(ids, Some(table), texts.join(" | "));
        }
    }
}

impl Session {
    fn blocks(&self, i: &mut usize) -> Vec<Block<'_>> {
        let mut out = Vec::new();
        while let Some(node) = self.nodes.get(*i) {
            let line = match node {
                Node::Para(p) => {
                    out.push(Block::Para(p, self.objects(*i).0));
                    *i += 1;
                    continue;
                }
                Node::Equation(e) => {
                    out.push(Block::Equation(e));
                    *i += 1;
                    continue;
                }
                Node::Raw(l) => l.as_str(),
            };
            if line.starts_with("CELL[") || line.starts_with("END ") || line.starts_with("TEXTBOX_BODY[") {
                break;
            }
            *i += 1;
            if let Some(pages) = line.strip_prefix("<!-- 쪽 ").and_then(|l| l.split('/').next()) {
                let (from, to) = pages.split_once('–').unwrap_or((pages, pages));
                if let (Ok(from), Ok(to)) = (from.parse(), to.parse()) {
                    out.push(Block::Page(from, to));
                }
            } else if line.starts_with("FIGURE[") {
                out.push(Block::Picture(line));
            } else if let Some(text) = line.strip_prefix("TEXT: ") {
                out.push(Block::Fixed(text));
            } else if opens(line) {
                let mut cells = Vec::new();
                let mut inner = self.blocks(i);
                while let Some(Node::Raw(l)) = self.nodes.get(*i) {
                    *i += 1;
                    if l.starts_with("END ") {
                        break;
                    }
                    let blocks = self.blocks(i);
                    if l.starts_with("CELL[") {
                        cells.push(Cell { line: l, blocks });
                    } else {
                        inner.extend(blocks);
                    }
                }
                out.push(if line.starts_with("TABLE[") {
                    let id = attr(line, "id").map_or("", |v| v.strip_prefix("tbl-").unwrap_or(v));
                    Block::Table { line, id, cells }
                } else if line.starts_with("TEXTBOX[") {
                    Block::Box(inner)
                } else {
                    Block::Caption(inner)
                });
            }
        }
        out
    }

    fn tree(&self) -> Vec<Block<'_>> {
        let mut i = 0;
        let mut out = Vec::new();
        while i < self.nodes.len() {
            out.extend(self.blocks(&mut i));
            // A stray end of something.
            i += 1;
        }
        out
    }

    /// The document's text from some place on, with the id of each
    /// paragraph. A table has a line per row, its cells by row and column:
    /// `r2c1` in table `s0-p4-c0` is `s0-p4-c0-r2c1`.
    pub fn read(&self, opts: &ReadOptions) -> Result<View, String> {
        let mut units = Units::default();
        units.blocks(&self.tree());
        let mut list = units.list;
        if let Some(page) = opts.page {
            let last = list.iter().filter_map(|u| u.page).map(|p| p.1).max();
            let last = last.ok_or("이 문서에는 쪽 정보가 없습니다")?;
            list.retain(|u| u.page.is_some_and(|(from, to)| (from..=to).contains(&page)));
            if list.is_empty() {
                return Err(format!("{page}쪽이 없습니다. 문서는 {last}쪽까지입니다"));
            }
        }
        page_of(list, opts)
    }

    /// Titles, tables and pictures, to find one's way.
    pub fn outline(&self, opts: &ReadOptions) -> Result<View, String> {
        let mut company: HashMap<&str, usize> = HashMap::new();
        for p in self.paras() {
            *company.entry(p.within.as_str()).or_default() += 1;
        }
        // The size of running text; that in small cells is another matter.
        let mut sizes: HashMap<i32, usize> = HashMap::new();
        for p in self.paras().filter(|p| company[p.within.as_str()] > 3) {
            *sizes.entry(self.font(p).0).or_default() += p.text.chars().count();
        }
        let body = sizes.iter().max_by_key(|(size, n)| (**n, **size)).map_or(0, |s| *s.0);
        let title = |p: &Para| {
            let (size, bold) = self.font(p);
            let long = p.text.chars().count();
            let stands_out = p.get("level").is_some_and(|l| l != "0") || bold || size > body;
            stands_out && !p.text.trim().is_empty() && long <= 60 && company[p.within.as_str()] > 3
        };
        fn walk(blocks: &[Block], title: &dyn Fn(&Para) -> bool, out: &mut Units) {
            for b in blocks {
                match b {
                    Block::Page(..) => out.blocks(std::slice::from_ref(b)),
                    Block::Para(p, kinds) if title(p) => {
                        out.add(vec![p.id.clone()], None, format!("[{}] {}", p.id, shown(&p.text, kinds)));
                    }
                    Block::Table { line, id, cells } => {
                        let text = cells.iter().flat_map(|c| &c.blocks).filter_map(|b| match b {
                            Block::Para(p, _) if !p.text.trim().is_empty() => Some(plain(p.text.trim())),
                            _ => None,
                        });
                        let text: Vec<String> = text.take(4).map(|t| t.chars().take(20).collect()).collect();
                        let get = |name| attr(line, name).unwrap_or("?");
                        let head = format!("[표 {id}] {}행 {}열: {}", get("rows"), get("cols"), text.join(" | "));
                        out.add(vec![id.to_string()], None, head);
                        cells.iter().for_each(|c| walk(&c.blocks, title, out));
                    }
                    Block::Picture(_) => out.blocks(std::slice::from_ref(b)),
                    Block::Caption(inner) => out.blocks(inner),
                    Block::Box(inner) => walk(inner, title, out),
                    _ => {}
                }
            }
        }
        let mut units = Units::default();
        walk(&self.tree(), &title, &mut units);
        page_of(units.list, opts)
    }

    /// Size and boldness of most of a paragraph.
    fn font(&self, p: &Para) -> (i32, bool) {
        let end = |i: usize| p.runs.get(i + 1).map_or(u32::MAX - 1, |r| r.at.min(u32::MAX - 1));
        let longest = (0..p.runs.len()).max_by_key(|i| end(*i).saturating_sub(p.runs[*i].at));
        let shape = p.runs[longest.unwrap_or(0)].shape;
        self.fonts.get(shape as usize).copied().unwrap_or((0, false))
    }

    /// Paragraphs and equations that hold `what`, blanks and case aside.
    pub fn search(&self, what: &str, most: usize) -> Vec<Found> {
        let fold = |s: &str| s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
        let what = fold(what);
        let mut out = Vec::new();
        let mut page = None;
        for (i, n) in self.nodes.iter().enumerate() {
            let (id, text) = match n {
                Node::Para(p) => (&p.id, &p.text),
                Node::Equation(e) => (&e.id, &e.script),
                Node::Raw(l) => {
                    if let Some(l) = l.strip_prefix("<!-- 쪽 ") {
                        page = l.split(['–', '/']).next().and_then(|n| n.parse().ok());
                    }
                    continue;
                }
            };
            if out.len() < most && !what.is_empty() && fold(text).contains(&what) {
                out.push(Found { id: id.clone(), page, text: shown(text, &self.objects(i).0) });
            }
        }
        out
    }
}

/// As many of the units as fit.
fn page_of(units: Vec<Unit>, opts: &ReadOptions) -> Result<View, String> {
    let start = match opts.from.as_deref().map(|id| id.trim_matches(['[', ']', ' '])) {
        Some(id) => {
            let id = ["par-", "cell-", "tbl-", "표 "].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id);
            units
                .iter()
                .position(|u| u.ids.iter().any(|i| i == id))
                .ok_or_else(|| format!("{id}번이 없습니다"))?
        }
        None => 0,
    };
    let limit = opts.limit.unwrap_or(DEFAULT_LIMIT);
    let mut text = String::new();
    let mut size = 0;
    let mut page = None;
    for (i, u) in units.iter().enumerate().skip(start) {
        let mut part = String::new();
        if u.page != page {
            if let Some((from, to)) = u.page {
                let pages = if from == to { from.to_string() } else { format!("{from}–{to}") };
                part.push_str(&format!("── {pages}쪽 ──\n"));
            }
        }
        if let (true, Some(table)) = (i == start, &u.table) {
            part.push_str(&format!("[표 {table}] (이어서)\n"));
        }
        part.push_str(&u.text);
        part.push('\n');
        let more = part.chars().count();
        // Only stop where reading can go on.
        if size > 0 && size + more > limit && !u.ids.is_empty() {
            return Ok(View { text, next: u.ids.first().cloned() });
        }
        text.push_str(&part);
        size += more;
        page = u.page;
    }
    Ok(View { text, next: None })
}
