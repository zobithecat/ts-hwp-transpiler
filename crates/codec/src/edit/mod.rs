//! Editing a document by the ids of its paragraphs.
//!
//! The editable Markdown export carries a document's text and its
//! formatting, and comes back as the same document (`export`, `import`,
//! `line_layout`). Its records are not for a language model to touch,
//! though: they are most of the file, and one wrong character in them
//! breaks it. A [`Session`] keeps the export, shows only ids and text
//! ([`Session::read`]), and takes edits by id ([`Session::apply`]).
//!
//! An edit says what it expects to find. One that doesn't fit is
//! skipped and reported with the text that is there, never guessed at.
//! [`Session::save`] opens the file it made and compares it with what
//! the edits asked for.

mod apply;
mod change;
mod check;
mod color;
mod keep;
mod rows;
mod view;

use std::collections::HashSet;

use hwp_transpiler_core::ir::{IrDocument, IrError, Section};
use serde::Serialize;

use crate::export::asset_footer::FORMAT_HEADER_ASSETS;
use crate::export::markdown::{
    to_markdown_export, AssetMode, LlmOptions, MdOptions, FORMAT_HEADER_LLM,
};
use crate::export::markdown_llm::{escape_text, inject_edit_color};
use crate::import::markdown_llm::{from_llm_markdown, looks_like_llm_format, unescape_text};

pub use apply::{Applied, Edit, Report, Skipped};
pub use check::{Check, Problem, Saved};
pub use view::{Found, ReadOptions, View};

use change::Run;

/// A document open for editing.
pub struct Session {
    nodes: Vec<Node>,
    /// The body as it was opened.
    original: String,
    /// The export's other file: pictures, header, line data.
    assets: String,
    /// Shape id and colour of the edit-colour marker.
    mark: Option<(u32, String)>,
    /// Size and boldness of each character shape, to tell titles.
    fonts: Vec<(i32, bool)>,
    /// Paragraphs inserted so far, for their ids.
    inserted: u32,
    deleted: Vec<Change>,
    looks: rows::Looks,
    /// Table rows inserted so far, for their ids.
    new_rows: u32,
    /// Merged cells that no longer start in the row their id names.
    moved: HashSet<String>,
    /// The sections as the source has them, if that is an HWPX.
    source: Vec<String>,
}

/// The lines of the export's body, those with text taken apart.
enum Node {
    Raw(String),
    Para(Para),
    Equation(Equation),
}

/// A `PARAGRAPH[…]` with its `TEXT:` line, or a `TEXT[…]` line.
struct Para {
    /// Without `par-`.
    id: String,
    /// The section, cell, text box or caption it is in.
    within: String,
    top: bool,
    attrs: Vec<(String, String)>,
    text: String,
    /// At least one.
    runs: Vec<Run>,
    /// XML parts in the text: UTF-16 offset, and what follows it.
    ctrls: Vec<(u32, String)>,
    /// The lines as they were, for as long as nothing changed.
    raw: Option<String>,
    /// What it held before the first edit.
    was: Option<Was>,
    new: bool,
}

#[derive(Clone)]
struct Was {
    text: String,
    runs: Vec<Run>,
    ctrls: Vec<(u32, String)>,
}

struct Equation {
    /// With its `eqn-`.
    id: String,
    head: String,
    script: String,
    raw: Option<String>,
    was: Option<String>,
}

/// One difference between the document as opened and as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    /// `replace`, `insert`, `delete`, `insert_row`, `delete_row`, or
    /// `color` with the text and its colour now.
    pub kind: &'static str,
    pub id: String,
    pub before: String,
    pub after: String,
}

impl Session {
    /// Open a document. Changed words are shown in `color` (`#RRGGBB`)
    /// if there is one.
    pub fn open(doc: &IrDocument, color: Option<&str>) -> Result<Self, IrError> {
        let mut llm = LlmOptions::default();
        let coloured = color.filter(|c| !c.is_empty()).map(|hex| {
            let mut doc = doc.clone();
            let id = inject_edit_color(&mut doc, hex);
            llm.edit_color = Some((id, hex.to_string()));
            doc
        });
        let doc = coloured.as_ref().unwrap_or(doc);
        let opts = MdOptions {
            llm: Some(llm),
            asset_mode: AssetMode::Split,
            skip_section_bytes: true,
            page_markers: true,
            ..MdOptions::default()
        };
        let files = to_markdown_export(doc, &opts);
        let mut session = Self::new(&files.main, files.assets.unwrap_or_default(), doc)?;
        let xml = |s: &Section| {
            let bytes = s.stream_bytes.as_ref().filter(|b| crate::hwpx::writer::looks_like_xml(b))?;
            String::from_utf8(bytes.clone()).ok()
        };
        session.source = doc.sections.iter().map(xml).collect::<Option<_>>().unwrap_or_default();
        Ok(session)
    }

    /// Open an export: the body, and its assets file if it has one.
    pub fn from_markdown(body: &str, assets: &str) -> Result<Self, IrError> {
        if !body.contains(FORMAT_HEADER_LLM) && !looks_like_llm_format(body) {
            return Err(IrError::Invalid("not a structured (format=llm) export".into()));
        }
        let at = body.find(FORMAT_HEADER_ASSETS).unwrap_or(body.len());
        let (body, inline) = body.split_at(at);
        let assets = if assets.is_empty() { inline } else { assets };
        let doc = from_llm_markdown(&join(body, assets))?;
        Self::new(body, assets.to_string(), &doc)
    }

    fn new(body: &str, assets: String, doc: &IrDocument) -> Result<Self, IrError> {
        let shapes = &doc.doc_info.char_shapes;
        Ok(Self {
            nodes: parse(body),
            original: body.to_string(),
            assets,
            mark: crate::edit_color::marker(body),
            fonts: shapes.iter().map(|s| (s.base_size, s.bold())).collect(),
            inserted: 0,
            deleted: Vec::new(),
            looks: rows::Looks::of(doc),
            new_rows: 0,
            moved: HashSet::new(),
            source: Vec::new(),
        })
    }

    /// The export's body with the edits in it.
    pub fn markdown(&self) -> String {
        self.body(self.mark.as_ref().map(|m| m.0))
    }

    /// The same, with what changed in the shape `mark`.
    fn body(&self, mark: Option<u32>) -> String {
        let lines: Vec<String> = self
            .nodes
            .iter()
            .map(|n| match n {
                Node::Raw(l) => l.clone(),
                Node::Para(p) => p.raw.clone().unwrap_or_else(|| p.lines(mark)),
                Node::Equation(e) => e.raw.clone().unwrap_or_else(|| e.lines()),
            })
            .collect();
        lines.join("\n")
    }

    /// The assets file that goes with [`Session::markdown`].
    pub fn assets(&self) -> &str {
        &self.assets
    }

    /// What the edits so far come to, in document order; colours
    /// and then deletions last.
    pub fn changes(&self) -> Vec<Change> {
        let mut out: Vec<Change> = Vec::new();
        // The cell of a new row the last paragraph was in.
        let mut cell = "";
        let mut colored = Vec::new();
        for n in &self.nodes {
            if let Node::Para(p) = n {
                colored.extend(p.colored());
                if let Some(row) = rows::new_row(&p.within) {
                    let text = view::plain(&p.text);
                    match out.iter_mut().find(|c| c.kind == "insert_row" && c.id == row) {
                        Some(c) => c.after.push_str(&format!("{}{text}", if cell == p.within { "⏎" } else { " | " })),
                        None => {
                            let (id, before) = (row.to_string(), String::new());
                            out.push(Change { kind: "insert_row", id, before, after: text });
                        }
                    }
                    cell = &p.within;
                    continue;
                }
            }
            let (kind, id, before, after) = match n {
                Node::Para(p) if p.new => ("insert", &p.id, "", &p.text),
                Node::Para(p) => match &p.was {
                    Some(w) if w.text != p.text => ("replace", &p.id, w.text.as_str(), &p.text),
                    _ => continue,
                },
                Node::Equation(e) => match &e.was {
                    Some(w) => ("replace", &e.id, w.as_str(), &e.script),
                    None => continue,
                },
                Node::Raw(_) => continue,
            };
            out.push(Change {
                kind,
                id: id.clone(),
                before: view::plain(before),
                after: view::plain(after),
            });
        }
        out.extend(colored);
        out.extend(self.deleted.iter().cloned());
        out
    }

    fn para(&self, at: usize) -> Option<&Para> {
        match self.nodes.get(at) {
            Some(Node::Para(p)) => Some(p),
            _ => None,
        }
    }

    fn paras(&self) -> impl Iterator<Item = &Para> {
        self.nodes.iter().filter_map(|n| match n {
            Node::Para(p) => Some(p),
            _ => None,
        })
    }

    /// The tables, pictures, equations and text boxes in the paragraph at
    /// `at`, and where the last one ends.
    fn objects(&self, at: usize) -> (Vec<&'static str>, usize) {
        let mut kinds = Vec::new();
        let mut end = at + 1;
        // A bare record may hold one that doesn't say `inline=1`.
        let mut bare = self.para(at).is_some_and(|p| p.top && p.text.is_empty());
        let mut depth = 0;
        for (i, n) in self.nodes.iter().enumerate().skip(at + 1) {
            let line = match n {
                Node::Para(_) if depth == 0 => break,
                Node::Para(_) => continue,
                Node::Equation(_) => {
                    if depth == 0 {
                        kinds.push("수식");
                        end = i + 1;
                        bare = false;
                    }
                    continue;
                }
                Node::Raw(l) if l.trim().is_empty() => continue,
                Node::Raw(l) => l.as_str(),
            };
            if depth == 0 {
                let kind = match line.split('[').next() {
                    Some("TABLE") => "표",
                    Some("FIGURE") => "그림",
                    Some("TEXTBOX") => "글상자",
                    // Of the picture before it.
                    Some("CAPTION" | "TEXT: " | "TEXT:") => "",
                    _ if line.starts_with("TEXT: ") => "",
                    _ => break,
                };
                if matches!(kind, "표" | "그림") && !line.contains(",inline=1") && !bare {
                    break;
                }
                if !kind.is_empty() {
                    kinds.push(kind);
                    bare = false;
                }
            }
            if opens(line) {
                depth += 1;
            } else if line.starts_with("END ") {
                depth -= 1;
            }
            if depth == 0 {
                end = i + 1;
            }
        }
        (kinds, end)
    }
}

/// Whether records up to an `END` line belong to this one.
fn opens(line: &str) -> bool {
    line.starts_with("TABLE[")
        || line.starts_with("TEXTBOX[")
        || line.starts_with("CAPTION[") && attr(line, "body") == Some("1")
}

/// Both files as the importer takes them.
fn join(body: &str, assets: &str) -> String {
    format!("{body}\n\n{assets}")
}

/// The value of an attribute of a record.
fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let inner = line.split_once('[')?.1.split(']').next()?;
    inner.split(',').find_map(|a| a.strip_prefix(name)?.strip_prefix('='))
}

fn parse(body: &str) -> Vec<Node> {
    let body = body.replace("\r\n", "\n");
    let lines: Vec<&str> = body.split('\n').collect();
    let mut nodes = Vec::with_capacity(lines.len());
    let mut within = vec![String::new()];
    let mut ids = HashSet::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let path = |prefix: &str| {
            attr(line, "id").map(|v| v.strip_prefix(prefix).unwrap_or(v).to_string()).unwrap_or_default()
        };
        if line.starts_with("PARAGRAPH[") || line.starts_with("TEXT[") {
            let top = line.starts_with('P');
            let text = if top {
                lines.get(i).and_then(|l| l.strip_prefix("TEXT:")).map(|t| t.strip_prefix(' ').unwrap_or(t))
            } else {
                line.split_once("]:").map(|(_, t)| t.strip_prefix(' ').unwrap_or(t))
            };
            let raw = if top && text.is_some() {
                i += 1;
                format!("{line}\n{}", lines[i - 1])
            } else {
                line.to_string()
            };
            let within = within.last().cloned().unwrap_or_default();
            let mut p = Para::parse(line, top, unescape_text(text.unwrap_or("")), within, raw);
            // Two records of one id: someone copied a line.
            for k in 2.. {
                if ids.insert(p.id.clone()) {
                    break;
                }
                let first = p.id.split('~').next().unwrap_or("").to_string();
                p.id = format!("{first}~{k}");
            }
            nodes.push(Node::Para(p));
            continue;
        }
        if line.starts_with("EQUATION[") {
            let mut script = Vec::new();
            let from = i;
            while let Some(l) = lines.get(i) {
                match l.strip_prefix("SCRIPT:") {
                    Some(s) => script.push(s.strip_prefix(' ').unwrap_or(s)),
                    None if l.starts_with("LATEX:") => {}
                    None => break,
                }
                i += 1;
            }
            nodes.push(Node::Equation(Equation {
                id: path(""),
                head: line.to_string(),
                script: script.join("\n"),
                raw: Some([&[line], &lines[from..i]].concat().join("\n")),
                was: None,
            }));
            continue;
        }
        if line.starts_with("SECTION[") {
            within = vec![path("")];
        } else if opens(line) {
            within.push(match line.strip_prefix("TEXTBOX[") {
                Some(_) => format!("{}-b0", path("box-")),
                None => path(""),
            });
        } else if line.starts_with("END ") && within.len() > 1 {
            within.pop();
        } else if let (true, Some(last)) =
            (line.starts_with("CELL[") || line.starts_with("TEXTBOX_BODY["), within.last_mut())
        {
            *last = path(if line.starts_with('C') { "cell-" } else { "box-" });
        }
        nodes.push(Node::Raw(line.to_string()));
    }
    nodes
}

impl Para {
    fn parse(line: &str, top: bool, text: String, within: String, raw: String) -> Self {
        let inner = line.split_once('[').map_or("", |x| x.1).split(']').next().unwrap_or("");
        let attrs: Vec<(String, String)> = inner
            .split(',')
            .map(|a| a.split_once('=').unwrap_or(("", a)))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        let get = |name: &str| attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str());
        let id = get(if top { "id" } else { "" }).unwrap_or("");
        let offset = |v: &str| if v == "$" { Some(u32::MAX) } else { v.parse().ok() };
        let mut runs: Vec<Run> = get("runs")
            .unwrap_or("")
            .split('|')
            .filter_map(|r| {
                let (at, shape) = r.split_once(':')?;
                let color = shape.strip_prefix('#').and_then(|s| u32::from_str_radix(s.split('/').next()?, 16).ok());
                Some(Run { at: offset(at)?, shape: shape.split('/').last()?.parse().ok()?, color })
            })
            .collect();
        if runs.is_empty() {
            let shape = get("char_shape").and_then(|v| v.parse().ok()).unwrap_or(0);
            runs.push(Run::new(0, shape));
        }
        let ctrls = get("ctrls")
            .unwrap_or("")
            .split('|')
            .filter_map(|c| {
                let (at, rest) = c.split_once(':')?;
                let at = offset(at)?;
                // Its look, also where that is the one of the text there:
                // the text may get another.
                let here = runs.iter().rev().find(|r| r.at <= at).map_or(0, |r| r.shape);
                Some((at, if rest.contains(':') { rest.to_string() } else { format!("{rest}:{here}") }))
            })
            .collect();
        Self {
            id: id.strip_prefix("par-").unwrap_or(id).to_string(),
            within,
            top,
            text,
            runs,
            ctrls,
            raw: Some(raw),
            was: None,
            new: false,
            attrs,
        }
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }

    /// The record, with what changed in the shape `mark`.
    fn lines(&self, mark: Option<u32>) -> String {
        let changed = match (mark, &self.was) {
            (None, _) => Vec::new(),
            (_, Some(was)) => change::changed_words(&was.text, &self.text),
            (_, None) if self.new => vec![(0, change::utf16_len(&self.text))],
            _ => Vec::new(),
        };
        let runs = change::runs_attr(&self.runs, change::utf16_len(&self.text), &changed, mark);
        let offset = |at: u32| if at == u32::MAX { "$".to_string() } else { at.to_string() };
        let looks: Vec<(u32, &str)> = match runs.is_empty() {
            true => Vec::new(),
            false => runs.split('|').filter_map(|r| r.split_once(':')).map(|r| (r.0.parse().unwrap_or(u32::MAX), r.1)).collect(),
        };
        let first = self.runs[0].shape.to_string();
        let ctrls = self.ctrls.iter().map(|(at, rest)| {
            let here = looks.iter().rev().find(|r| r.0 <= *at).map_or(first.as_str(), |r| r.1);
            let (key, shape) = rest.split_once(':').unwrap_or((rest, ""));
            if here == shape { format!("{}:{key}", offset(*at)) } else { format!("{}:{rest}", offset(*at)) }
        });
        let ctrls: Vec<String> = ctrls.collect();
        let mut attrs = Vec::new();
        for (k, v) in &self.attrs {
            match k.as_str() {
                // No longer true.
                "runs" | "lineseg" => {}
                "ctrls" => attrs.push(format!("ctrls={}", ctrls.join("|"))),
                "char_shape" => {
                    attrs.push(format!("char_shape={}", self.runs[0].shape));
                    if !runs.is_empty() {
                        attrs.push(format!("runs={runs}"));
                    }
                }
                "" => attrs.push(v.clone()),
                // Without a level a leading `#` would make a heading.
                "id" if self.text.starts_with('#') && self.get("level").is_none() => {
                    attrs.push(format!("id={v},level=0"));
                }
                _ => attrs.push(format!("{k}={v}")),
            }
        }
        let attrs = attrs.join(",");
        let text = escape_text(&self.text);
        match (self.top, text.is_empty()) {
            (true, true) => format!("PARAGRAPH[{attrs}]"),
            (true, false) => format!("PARAGRAPH[{attrs}]\nTEXT: {text}"),
            (false, _) => format!("TEXT[{attrs}]: {text}"),
        }
    }
}

impl Equation {
    fn lines(&self) -> String {
        let mut out = self.head.clone();
        for l in self.script.lines() {
            out.push_str(&format!("\nSCRIPT: {l}"));
        }
        let latex = hwp_transpiler_core::formula::to_latex(&self.script);
        if !latex.is_empty() {
            out.push_str(&format!("\nLATEX: {latex}"));
        }
        out
    }
}
