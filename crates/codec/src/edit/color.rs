//! Giving text a colour and leaving it as it is otherwise.

use std::collections::HashMap;

use hwp_transpiler_core::ir::IrDocument;

use super::apply::{applied, chars, locate_all, Outcome};
use super::change::{paint, painted, utf16_len};
use super::check::Problem;
use super::{attr, view, Change, Node, Para, Session, Was};
use crate::export::markdown_llm::llm_text;
use crate::inline_objects::MARK;

impl Session {
    pub(super) fn color(&mut self, id: &str, old: Option<&str>, color: &str) -> Outcome {
        let hex = color.trim().strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        let rgb = hex
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .ok_or("color는 #FF0000처럼 적습니다")?;
        // The coloured shapes are copies made next to the mark's.
        if self.mark.is_none() {
            return Err("바뀐 글을 표시할 색 없이 연 문서라서 색을 바꿀 수 없습니다".into());
        }
        let targets = self.targets(id)?;

        // Per paragraph, the characters to paint.
        let mut ranges: Vec<(usize, usize, usize)> = Vec::new();
        match old.map(|o| chars(&view::typed(o).0)) {
            None => {
                let all = targets.iter().filter_map(|at| Some((*at, 0, self.para(*at)?.text.chars().count())));
                ranges.extend(all);
            }
            Some(old) if old.is_empty() => return Err("old가 비었습니다. 문단이나 칸 전체라면 old를 빼세요".into()),
            Some(old) => {
                let mut near = Vec::new();
                for at in &targets {
                    let Some(p) = self.para(*at) else { continue };
                    let (found, loose) = locate_all(&chars(&p.text), &old);
                    let list = if loose { &mut near } else { &mut ranges };
                    list.extend(found.into_iter().map(|from| (*at, from, from + old.len())));
                }
                if ranges.is_empty() {
                    ranges = near;
                }
                match ranges.len() {
                    0 => return Err("old가 이 자리에 없습니다".into()),
                    1 => {}
                    n => return Err(format!("old가 이 자리에 {n}번 나옵니다. 앞뒤 글을 더 적거나 문단 번호로 나누어 적어야 합니다")),
                }
            }
        }

        let mut texts = Vec::new();
        for (at, from, to) in ranges {
            let Some(Node::Para(p)) = self.nodes.get_mut(at) else { continue };
            let text = chars(&p.text);
            if text[from..to].iter().all(|c| *c == MARK || c.is_whitespace()) {
                continue;
            }
            p.paint(&text, from, to, rgb);
            texts.push(view::plain(&text[from..to].iter().collect::<String>()));
        }
        if texts.is_empty() {
            return Err("색을 바꿀 글이 없습니다".into());
        }
        let mut done = applied(id.trim().to_string(), format!("색 #{rgb:06X}: {}", texts.join(" | ")));
        if texts.len() > 1 {
            done.note = Some(format!("문단 {}개의 색을 바꿨습니다", texts.len()));
        }
        Ok(vec![done])
    }

    /// The paragraphs of what an id names: one of them, or all in a cell,
    /// in the cells that start in a row, or in a table.
    fn targets(&self, id: &str) -> Result<Vec<usize>, String> {
        let bare = id.trim().trim_start_matches('[').trim_end_matches(']');
        let bare = ["표 ", "par-", "cell-", "tbl-", "box-"].iter().find_map(|p| bare.strip_prefix(p)).unwrap_or(bare).trim();
        let all = |fits: &dyn Fn(&Para) -> bool| -> Vec<usize> {
            (0..self.nodes.len()).filter(|i| self.para(*i).is_some_and(fits)).collect()
        };
        let one = all(&|p| p.id == bare);
        if !one.is_empty() {
            return Ok(one);
        }
        // Nested tables too: their ids start with that of the cell.
        let under = |p: &Para, owner: &str| p.within.strip_prefix(owner).is_some_and(|r| r.is_empty() || r.starts_with('-'));
        let record = |start: &str, prefix: &str| {
            self.nodes.iter().any(|n| match n {
                Node::Raw(l) => l.starts_with(start) && attr(l, "id").and_then(|v| v.strip_prefix(prefix)) == Some(bare),
                _ => false,
            })
        };
        let found = if record("TABLE[", "tbl-") {
            // Not its caption.
            let cell = |rest: &str| rest.strip_prefix(['r', 'n']).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
            all(&|p| p.within.strip_prefix(bare).and_then(|r| r.strip_prefix('-')).is_some_and(cell))
        } else if record("CELL[", "cell-") || !all(&|p| p.within == bare).is_empty() {
            all(&|p| under(p, bare))
        } else if self.nodes.iter().any(|n| matches!(n, Node::Equation(e) if e.id == bare)) {
            return Err("수식의 색은 바꿀 수 없습니다".into());
        } else {
            let row = format!("{bare}c");
            let starts_here = |p: &Para| {
                let Some(rest) = p.within.strip_prefix(&row) else { return false };
                let col = rest.split('-').next().unwrap_or("");
                !col.is_empty() && col.bytes().all(|b| b.is_ascii_digit()) && !self.moved.contains(&format!("{row}{col}"))
            };
            all(&starts_here)
        };
        if found.is_empty() {
            return Err(format!("{bare}번 문단, 칸, 행, 표가 없거나 글이 없습니다"));
        }
        Ok(found)
    }

    /// Text of the session that doesn't have its colour in the file.
    pub(super) fn uncolored(&self, file: &IrDocument) -> Vec<Problem> {
        let mut wanted: HashMap<String, Vec<(&Para, Vec<Option<u32>>)>> = HashMap::new();
        for p in self.paras() {
            let len = utf16_len(&p.text);
            let colors = painted(&p.runs, len);
            if colors.is_empty() || p.raw.is_some() {
                continue;
            }
            let at = |i: u32| colors.iter().find(|c| (c.0..c.1).contains(&i)).map(|c| c.2);
            wanted.entry(bare(&p.text)).or_default().push((p, each(&p.text, at)));
        }
        if wanted.is_empty() {
            return Vec::new();
        }
        for s in &file.sections {
            crate::inline_objects::walk(&s.paragraphs, &mut |p| {
                let (text, runs, _) = llm_text(p);
                let Some(list) = wanted.get_mut(&bare(&text)) else { return };
                let shape = |i: u32| {
                    let run = runs.iter().rev().find(|r| r.0 <= i)?;
                    let c = file.doc_info.char_shapes.get(run.1 as usize)?.color;
                    Some((c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF)
                };
                let there = each(&text, shape);
                let fits = |want: &[Option<u32>]| want.iter().zip(&there).all(|(w, t)| w.is_none() || w == t);
                if let Some(i) = list.iter().position(|w| fits(&w.1)) {
                    list.remove(i);
                }
            });
        }
        let left = wanted.into_values().flatten();
        left.map(|(p, _)| Problem { kind: "missing", record: format!("색: {}", view::plain(&p.text)) }).collect()
    }
}

fn bare(text: &str) -> String {
    text.replace(MARK, "")
}

/// Something about each character that isn't an object, by its offset.
fn each(text: &str, of: impl Fn(u32) -> Option<u32>) -> Vec<Option<u32>> {
    let mut at = 0;
    let mut out = Vec::new();
    for c in text.chars() {
        if c != MARK {
            out.push(of(at));
        }
        at += c.len_utf16() as u32;
    }
    out
}

impl Para {
    fn paint(&mut self, text: &[char], from: usize, to: usize, color: u32) {
        if !self.new && self.was.is_none() {
            self.was = Some(Was { text: self.text.clone(), runs: self.runs.clone(), ctrls: self.ctrls.clone() });
        }
        self.raw = None;
        let len = utf16_len(&self.text);
        let mut at: u32 = text[..from].iter().map(|c| c.len_utf16() as u32).sum();
        // Around the objects in it: they have looks of their own.
        for part in text[from..to].split_inclusive(|c| *c == MARK) {
            let end = at + part.iter().map(|c| c.len_utf16() as u32).sum::<u32>();
            let object = u32::from(part.last() == Some(&MARK));
            self.runs = paint(&self.runs, len, at, end - object, color);
            at = end;
        }
    }

    /// The colours its text was given, each with that text.
    pub(super) fn colored(&self) -> Vec<Change> {
        if self.was.is_none() && !self.new {
            return Vec::new();
        }
        let units: Vec<u16> = self.text.encode_utf16().collect();
        let mut out: Vec<Change> = Vec::new();
        for (from, to, color) in painted(&self.runs, units.len() as u32) {
            let text = view::plain(&String::from_utf16_lossy(&units[from as usize..to as usize]));
            let after = format!("#{color:06X}");
            match out.iter_mut().find(|c| c.after == after) {
                Some(c) => c.before.push_str(&format!(" … {text}")),
                None => out.push(Change { kind: "color", id: self.id.clone(), before: text, after }),
            }
        }
        out
    }
}
