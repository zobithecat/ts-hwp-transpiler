//! Taking edits by paragraph id.

use serde::{Deserialize, Serialize};

use super::change::{alike, carry, carry_runs, hunks, narrow, paint, painted, utf16_len, Run};
use super::{view, Change, Node, Para, Session, Was};
use crate::inline_objects::MARK;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    /// Put `new` in the place of `old`, which must be in the paragraph
    /// exactly once. For a blank paragraph `old` is empty.
    Replace { id: String, old: String, new: String },
    /// New paragraphs, one per line of `text`, that look like `like` or
    /// else like the text next to them.
    Insert {
        #[serde(default)]
        after: Option<String>,
        #[serde(default)]
        before: Option<String>,
        #[serde(default)]
        like: Option<String>,
        text: String,
    },
    /// Take out the paragraph that holds `old`.
    Delete { id: String, old: String },
    /// A table row like the one it goes next to, named by its id or that
    /// of a cell in it. `cells` has a text for each of that row's cells
    /// that aren't merged with others above or below; without it they
    /// are blank.
    InsertRow {
        #[serde(default)]
        after: Option<String>,
        #[serde(default)]
        before: Option<String>,
        #[serde(default)]
        cells: Option<Vec<String>>,
    },
    /// Take out the table row with a cell that holds `old`.
    DeleteRow { id: String, old: String },
    /// Give text a colour, `#RRGGBB`, and leave it as it is otherwise:
    /// `old`, or all of the paragraph, cell, row or table.
    Color {
        id: String,
        #[serde(default)]
        old: Option<String>,
        color: String,
    },
}

/// What came of a list of edits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub applied: Vec<Applied>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Applied {
    /// Which of the edits, from 0.
    pub index: usize,
    pub id: String,
    /// The paragraph's or row's text now; empty if it is gone.
    pub text: String,
    /// What the edit did that one may not expect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `index` is for `run` to fill in.
pub(super) fn applied(id: String, text: String) -> Applied {
    Applied { index: 0, id, text, note: None }
}

/// An edit that was left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub index: usize,
    pub id: String,
    pub reason: String,
    /// The text that is there, if there is such a paragraph.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

pub(super) type Outcome = Result<Vec<Applied>, String>;

impl Session {
    /// Apply each edit that fits, in order, each on the result of the
    /// ones before it.
    pub fn apply(&mut self, edits: &[Edit]) -> Report {
        self.run(edits.iter().map(|e| Ok(e.clone())).collect())
    }

    /// The same for a JSON array. An item that isn't an edit is skipped
    /// like one that doesn't fit; only what isn't an array is an error.
    pub fn apply_json(&mut self, json: &str) -> Result<Report, String> {
        let items: Vec<serde_json::Value> = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let edits = items
            .into_iter()
            .map(|v| {
                let id = v.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                serde_json::from_value(v).map_err(|e| (id, e.to_string()))
            })
            .collect();
        Ok(self.run(edits))
    }

    fn run(&mut self, edits: Vec<Result<Edit, (String, String)>>) -> Report {
        let mut report = Report::default();
        let nowhere = String::new();
        for (index, edit) in edits.into_iter().enumerate() {
            let edit = match edit {
                Ok(edit) => edit,
                Err((id, why)) => {
                    let reason = format!("편집 형식이 아닙니다: {why}");
                    report.skipped.push(Skipped { index, id, reason, current: None });
                    continue;
                }
            };
            let (id, outcome) = match &edit {
                Edit::Replace { id, old, new } => (id, self.replace(id, old, new)),
                Edit::Delete { id, old } => (id, self.delete(id, old)),
                Edit::Insert { after, before, like, text } => match (after, before) {
                    (Some(id), None) => (id, self.insert(id, true, like.as_deref(), text)),
                    (None, Some(id)) => (id, self.insert(id, false, like.as_deref(), text)),
                    _ => (
                        after.as_ref().unwrap_or(text),
                        Err("after와 before 중 하나만 적어야 합니다".into()),
                    ),
                },
                Edit::InsertRow { after, before, cells } => match (after, before) {
                    (Some(id), None) => (id, self.insert_row(id, true, cells.as_deref())),
                    (None, Some(id)) => (id, self.insert_row(id, false, cells.as_deref())),
                    _ => (
                        after.as_ref().unwrap_or(&nowhere),
                        Err("after와 before 중 하나만 적어야 합니다".into()),
                    ),
                },
                Edit::DeleteRow { id, old } => (id, self.delete_row(id, old)),
                Edit::Color { id, old, color } => (id, self.color(id, old.as_deref(), color)),
            };
            match outcome {
                Ok(done) => report.applied.extend(done.into_iter().map(|a| Applied { index, ..a })),
                Err(reason) => report.skipped.push(Skipped {
                    index,
                    id: id.clone(),
                    reason,
                    current: self.find(id).ok().map(|at| self.shown(at)),
                }),
            }
        }
        report
    }

    /// The node an id names: a paragraph, an equation, a cell with one
    /// paragraph, or the table or picture a paragraph is there for.
    pub(super) fn find(&self, id: &str) -> Result<usize, String> {
        let id = id.trim().trim_start_matches('[').trim_end_matches(']');
        let bare = ["par-", "cell-", "tbl-", "box-"].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id);
        let at = |want: &str| {
            self.nodes.iter().position(|n| match n {
                Node::Para(p) => p.id == want,
                Node::Equation(e) => e.id == id,
                Node::Raw(_) => false,
            })
        };
        if let Some(i) = at(bare) {
            return Ok(i);
        }
        let inside: Vec<usize> = (0..self.nodes.len())
            .filter(|i| self.para(*i).is_some_and(|p| p.within == bare))
            .collect();
        match inside[..] {
            [one] => return Ok(one),
            [first, ..] if !bare.is_empty() => {
                let p = self.para(first).map_or("", |p| p.id.as_str());
                return Err(format!(
                    "{bare}에는 문단이 {}개 있습니다. {p}처럼 문단 번호를 적어야 합니다",
                    inside.len()
                ));
            }
            _ => {}
        }
        bare.rsplit_once("-c")
            .and_then(|(owner, n)| n.parse::<u32>().ok().and_then(|_| at(owner)))
            .ok_or_else(|| format!("{id}번 문단이 없습니다"))
    }

    fn shown(&self, at: usize) -> String {
        match &self.nodes[at] {
            Node::Para(p) => view::shown(&p.text, &self.objects(at).0),
            Node::Equation(e) => e.script.clone(),
            Node::Raw(_) => String::new(),
        }
    }

    fn replace(&mut self, id: &str, old: &str, new: &str) -> Outcome {
        let at = self.find(id)?;
        let kinds = self.objects(at).0;
        let line_breaks = |s: &str| s.matches('\n').count();
        if line_breaks(new) > line_breaks(old) && matches!(self.nodes[at], Node::Para(_)) {
            return Err("새 문단은 insert로 넣습니다. 문단 안에서 줄만 바꾸려면 ⏎를 씁니다".into());
        }
        let ((old, had), (new, has)) = (view::typed(old), view::typed(new));
        printable(&new)?;
        if had != has {
            return Err("⟦표⟧, ⟦그림⟧, ⟦수식⟧, ⟦글상자⟧ 표시는 old와 new에 똑같이 있어야 합니다".into());
        }
        if old == new {
            return Err("old와 new가 같습니다".into());
        }
        let found;
        let done = match &mut self.nodes[at] {
            Node::Equation(e) => {
                let text = chars(&e.script);
                let (from, _) = locate(&text, &chars(&old))?;
                let to = from + old.chars().count();
                let script = [&text[..from], &chars(&new), &text[to..]].concat().iter().collect::<String>();
                if script.trim().is_empty() {
                    return Err("수식은 비울 수 없습니다".into());
                }
                let was = std::mem::replace(&mut e.script, script);
                e.was.get_or_insert(was);
                e.raw = None;
                applied(e.id.clone(), e.script.clone())
            }
            Node::Para(p) => {
                let marks = p.text.matches(MARK).count();
                if marks != kinds.len() {
                    return Err("표나 그림만 있는 문단입니다. 글은 insert로 앞이나 뒤에 넣습니다".into());
                }
                let text = chars(&p.text);
                found = locate(&text, &chars(&old))?;
                let to = found.0 + old.chars().count();
                p.set(&text, found.0, to, &chars(&new), found.1);
                applied(p.id.clone(), view::shown(&p.text, &kinds))
            }
            Node::Raw(_) => return Err("고칠 수 없는 줄입니다".into()),
        };
        Ok(vec![done])
    }

    fn insert(&mut self, id: &str, after: bool, like: Option<&str>, text: &str) -> Outcome {
        let at = self.find(id)?;
        let Some(anchor) = self.para(at) else {
            return Err("수식 옆에는 문단을 넣을 수 없습니다. 수식이 든 문단 번호를 적어야 합니다".into());
        };
        let like = match like {
            Some(id) => self.para(self.find(id)?).ok_or("like는 문단 번호여야 합니다")?,
            None => self.nearest_text(at).unwrap_or(anchor),
        };
        let (within, top) = (anchor.within.clone(), anchor.top);
        let shape = like.main_shape();
        let copied: Vec<(String, String)> = ["level", "para_shape", "char_shape", "style"]
            .iter()
            .filter_map(|k| Some((k.to_string(), like.get(k)?.to_string())))
            .collect();

        let text = text.replace("\r\n", "\n");
        let mut made = Vec::new();
        for line in text.trim_matches('\n').split('\n') {
            let (line, kinds) = view::typed(line);
            printable(&line)?;
            if !kinds.is_empty() {
                return Err("새 문단에는 표, 그림, 수식을 넣을 수 없습니다".into());
            }
            made.push(line);
        }
        let mut place = if after { self.objects(at).1 } else { at };
        // Past the blank line that ends a record.
        if after && top && matches!(self.nodes.get(place), Some(Node::Raw(l)) if l.is_empty()) {
            place += 1;
        }
        let mut done = Vec::new();
        for line in made {
            self.inserted += 1;
            let id = format!("new-{}", self.inserted);
            let mut attrs = vec![(if top { "id" } else { "" }.to_string(), format!("par-{id}"))];
            attrs.extend(copied.iter().cloned());
            done.push(applied(id.clone(), view::plain(&line)));
            let para = Para {
                id,
                within: within.clone(),
                top,
                attrs,
                text: line,
                runs: vec![Run::new(0, shape)],
                ctrls: Vec::new(),
                raw: None,
                was: None,
                new: true,
            };
            self.nodes.insert(place, Node::Para(para));
            place += 1;
            if top {
                self.nodes.insert(place, Node::Raw(String::new()));
                place += 1;
            }
        }
        Ok(done)
    }

    /// The closest paragraph with text of its own around the one at `at`,
    /// or that one.
    fn nearest_text(&self, at: usize) -> Option<&Para> {
        let within = &self.para(at)?.within;
        let good = |i: usize| {
            self.para(i)
                .filter(|p| p.within == *within && p.text.chars().any(|c| c != MARK && !c.is_whitespace()))
        };
        good(at)
            .or_else(|| (0..at).rev().find_map(good))
            .or_else(|| (at + 1..self.nodes.len()).find_map(good))
    }

    fn delete(&mut self, id: &str, old: &str) -> Outcome {
        let at = self.find(id)?;
        let (kinds, _) = self.objects(at);
        let Some(p) = self.para(at) else {
            return Err("문단만 지울 수 있습니다".into());
        };
        if !kinds.is_empty() {
            return Err(format!("표, 그림, 수식, 글상자가 든 문단은 지울 수 없습니다 (있는 것: {})", kinds.join(", ")));
        }
        if !p.ctrls.is_empty() || p.get("col_def").is_some() {
            return Err("필드, 각주, 머리말처럼 보이지 않는 요소가 든 문단은 지울 수 없습니다. 글은 replace로 비울 수 있습니다".into());
        }
        let old = chars(&view::typed(old).0);
        if old.is_empty() != p.text.is_empty() || !old.is_empty() && locate_all(&chars(&p.text), &old).0.is_empty() {
            return Err("old가 이 문단의 글과 다릅니다".into());
        }
        let within = p.within.clone();
        let others = |i: &usize| *i != at && self.para(*i).is_some_and(|q| q.within == within);
        let next = (at + 1..self.nodes.len()).find(others);
        if next.is_none() && (0..at).rev().find(others).is_none() {
            return Err("하나뿐인 문단은 지울 수 없습니다. 글은 replace로 비울 수 있습니다".into());
        }
        let Node::Para(gone) = self.nodes.remove(at) else { unreachable!() };
        if gone.top && matches!(self.nodes.get(at), Some(Node::Raw(l)) if l.is_empty()) {
            self.nodes.remove(at);
        }
        // What comes next still starts a page, or a column.
        for name in ["page_break", "column_break"] {
            let Some(v) = gone.get(name) else { continue };
            let next = (at..self.nodes.len()).find(|i| self.para(*i).is_some_and(|q| q.within == within));
            if let Some(Node::Para(q)) = next.and_then(|i| self.nodes.get_mut(i)) {
                if q.get(name).is_none() {
                    q.attrs.push((name.into(), v.into()));
                    q.raw = None;
                }
            }
        }
        if !gone.new {
            let before = gone.was.map_or(gone.text, |w| w.text);
            self.deleted.push(Change {
                kind: "delete",
                id: gone.id.clone(),
                before: view::plain(&before),
                after: String::new(),
            });
        }
        Ok(vec![applied(gone.id, String::new())])
    }
}

impl Para {
    /// The shape most of the text has.
    pub(super) fn main_shape(&self) -> u32 {
        let len = utf16_len(&self.text);
        let mut best = (0, self.runs[0].shape);
        for r in &self.runs {
            let of = |i: usize| {
                let end = self.runs.get(i + 1).map_or(len, |n| n.at.min(len));
                end.saturating_sub(self.runs[i].at)
            };
            let total = (0..self.runs.len()).filter(|i| self.runs[*i].shape == r.shape).map(of).sum::<u32>();
            if total > best.0 {
                best = (total, r.shape);
            }
        }
        best.1
    }

    /// `old[from..to]` becomes `new`. With `loose`, characters that are
    /// only alike stay as they were.
    fn set(&mut self, old: &[char], from: usize, to: usize, new: &[char], loose: bool) {
        let key: fn(char) -> char = if loose { alike } else { |c| c };
        let mut list = hunks(&old[from..to], new, key);
        list.iter_mut().for_each(|h| {
            (h.o0, h.o1) = (h.o0 + from, h.o1 + from);
            (h.n0, h.n1) = (h.n0 + from, h.n1 + from);
        });
        let mut text: Vec<char> = Vec::with_capacity(old.len() + new.len());
        let mut at = 0;
        for h in &list {
            text.extend(&old[at..h.o0]);
            text.extend(&new[h.n0 - from..h.n1 - from]);
            at = h.o1;
        }
        text.extend(&old[at..]);

        let list = narrow(&list, old, &text, key);
        let was = Was { text: self.text.clone(), runs: self.runs.clone(), ctrls: self.ctrls.clone() };
        self.runs = carry_runs(&self.runs, old, &text, &list);
        self.ctrls.iter_mut().for_each(|c| c.0 = carry(c.0, old, &text, &list));
        self.text = text.into_iter().collect();
        self.raw = None;
        if self.new {
            return;
        }
        let was = self.was.take().unwrap_or(was);
        if was.text == self.text {
            // Back to how it was, formatting too, but for the colours.
            let len = utf16_len(&self.text);
            let colors = painted(&self.runs, len);
            self.runs = colors.iter().fold(was.runs.clone(), |runs, c| paint(&runs, len, c.0, c.1, c.2));
            self.ctrls = was.ctrls.clone();
            if !colors.is_empty() {
                self.was = Some(was);
            }
        } else {
            self.was = Some(was);
        }
    }
}

pub(super) fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

/// XML takes no other control characters.
pub(super) fn printable(s: &str) -> Result<(), String> {
    match s.chars().find(|c| c.is_control() && !matches!(c, '\n' | '\t')) {
        Some(c) => Err(format!("쓸 수 없는 제어 문자가 있습니다: U+{:04X}", c as u32)),
        None => Ok(()),
    }
}

/// Where `part` is in `text`; if nowhere, where something alike is.
pub(super) fn locate_all(text: &[char], part: &[char]) -> (Vec<usize>, bool) {
    let all = |key: fn(char) -> char| -> Vec<usize> {
        text.windows(part.len().max(1))
            .enumerate()
            .filter(|(_, w)| w.iter().zip(part).all(|(a, b)| key(*a) == key(*b)))
            .map(|(i, _)| i)
            .collect()
    };
    let exact = all(|c| c);
    if exact.is_empty() { (all(alike), true) } else { (exact, false) }
}

/// The one place `part` is in, and whether it is only alike.
fn locate(text: &[char], part: &[char]) -> Result<(usize, bool), String> {
    if part.is_empty() {
        return match text.is_empty() {
            true => Ok((0, false)),
            false => Err("빈 문단이 아닙니다. 바꿀 글을 old에 적어야 합니다".into()),
        };
    }
    let (at, loose) = locate_all(text, part);
    match at[..] {
        [one] => Ok((one, loose)),
        [] => Err("old가 이 문단에 없습니다".into()),
        _ => Err(format!("old가 이 문단에 {}번 나옵니다. 앞뒤 글을 더 적어야 합니다", at.len())),
    }
}
