//! What changed between two texts, and where the formatting of the old
//! one goes in the new one.

/// From here on, UTF-16 offset or `u32::MAX` for the end, this shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Run {
    pub at: u32,
    pub shape: u32,
    /// The shape's own colour, or this one: `0xRRGGBB`.
    pub color: Option<u32>,
}

impl Run {
    pub fn new(at: u32, shape: u32) -> Self {
        Self { at, shape, color: None }
    }

    fn looks_like(&self, other: &Run) -> bool {
        (self.shape, self.color) == (other.shape, other.color)
    }
}

/// `old[o0..o1]` became `new[n0..n1]`; characters, not bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Hunk {
    pub o0: usize,
    pub o1: usize,
    pub n0: usize,
    pub n1: usize,
}

pub(super) fn utf16_len(s: &str) -> u32 {
    s.encode_utf16().count() as u32
}

/// Characters a language model tends to write for one another.
pub(super) fn alike(c: char) -> char {
    match c {
        '\n' => '\n',
        '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
        '\u{201C}' | '\u{201D}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{318D}' | '\u{2022}' | '\u{2027}' | '\u{30FB}' => '·',
        '\u{FF5E}' | '\u{223C}' => '~',
        c if c.is_whitespace() => ' ',
        c => c,
    }
}

/// Words, numbers with their separators, and single other characters.
fn words(text: &[char]) -> Vec<(usize, usize)> {
    // `ㆍ` counts as a letter, and stands for `·`.
    let letter = |c: char| alike(c).is_alphanumeric();
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let from = i;
        i += 1;
        if letter(text[from]) {
            while i < text.len() {
                let number = matches!(text[i], ',' | '.')
                    && text[i - 1].is_ascii_digit()
                    && text.get(i + 1).is_some_and(char::is_ascii_digit);
                if !letter(text[i]) && !number {
                    break;
                }
                i += 1;
            }
        }
        out.push((from, i));
    }
    out
}

/// The words that differ, taking characters with the same `key` as same.
pub(super) fn hunks(old: &[char], new: &[char], key: fn(char) -> char) -> Vec<Hunk> {
    let hash = |text: &[char], w: &(usize, usize)| {
        text[w.0..w.1].iter().fold(0xcbf2_9ce4_8422_2325u64, |h, c| {
            (h ^ u64::from(key(*c) as u32)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    let (a, b) = (words(old), words(new));
    let ha: Vec<u64> = a.iter().map(|w| hash(old, w)).collect();
    let hb: Vec<u64> = b.iter().map(|w| hash(new, w)).collect();
    let mut same = crate::line_layout::matches(&ha, &hb);
    same.sort_unstable();
    same.push((a.len(), b.len()));
    let start = |list: &[(usize, usize)], i: usize, len: usize| list.get(i).map_or(len, |w| w.0);
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in same {
        if x > i || y > j {
            out.push(Hunk {
                o0: start(&a, i, old.len()),
                o1: start(&a, x, old.len()),
                n0: start(&b, j, new.len()),
                n1: start(&b, y, new.len()),
            });
        }
        (i, j) = (x + 1, y + 1);
    }
    out
}

/// The same hunks without what is the same at either end of them.
pub(super) fn narrow(list: &[Hunk], old: &[char], new: &[char], key: fn(char) -> char) -> Vec<Hunk> {
    let same = |a: char, b: char| key(a) == key(b);
    list.iter()
        .map(|h| {
            let mut h = *h;
            while h.o0 < h.o1 && h.n0 < h.n1 && same(old[h.o0], new[h.n0]) {
                h.o0 += 1;
                h.n0 += 1;
            }
            while h.o0 < h.o1 && h.n0 < h.n1 && same(old[h.o1 - 1], new[h.n1 - 1]) {
                h.o1 -= 1;
                h.n1 -= 1;
            }
            h
        })
        .collect()
}

/// Where the place before character `at` of the old text is in the new
/// one. New text goes with what it replaces, or else with what is before
/// it; the start stays the start.
fn moved(at: usize, hunks: &[Hunk]) -> usize {
    let mut shift = 0isize;
    for h in hunks {
        let insertion = h.o0 == h.o1;
        if at < h.o0 || at == h.o0 && (!insertion || at == 0) {
            break;
        }
        if at < h.o1 {
            // Inside: with the greater part.
            return if (at - h.o0) * 2 >= h.o1 - h.o0 { h.n1 } else { h.n0 };
        }
        shift = h.n1 as isize - h.o1 as isize;
    }
    (at as isize + shift) as usize
}

/// UTF-16 offset of each character, and of the end.
fn offsets(text: &[char]) -> Vec<u32> {
    let mut at = 0;
    let mut out = vec![0];
    for c in text {
        at += c.len_utf16() as u32;
        out.push(at);
    }
    out
}

/// Carry offsets over from the old text to the new one.
pub(super) fn carry(at: u32, old: &[char], new: &[char], hunks: &[Hunk]) -> u32 {
    if at == u32::MAX {
        return at;
    }
    let from = offsets(old).partition_point(|x| *x < at).min(old.len());
    offsets(new)[moved(from, hunks).min(new.len())]
}

/// The runs for the new text. One whose text is all gone goes too.
pub(super) fn carry_runs(runs: &[Run], old: &[char], new: &[char], hunks: &[Hunk]) -> Vec<Run> {
    let (len, new_len) = (*offsets(old).last().unwrap_or(&0), *offsets(new).last().unwrap_or(&0));
    let to: Vec<u32> = runs.iter().map(|r| carry(r.at, old, new, hunks)).collect();
    let mut out: Vec<Run> = Vec::new();
    for (i, r) in runs.iter().enumerate() {
        let had = runs.get(i + 1).map_or(len, |n| n.at.min(len)) > r.at.min(len);
        let has = to.get(i + 1).map_or(new_len, |n| (*n).min(new_len)) > to[i].min(new_len);
        if had && !has && new_len > 0 {
            continue;
        }
        // An emptied paragraph keeps the shape it starts with.
        if new_len == 0 && !out.is_empty() && r.at != u32::MAX {
            continue;
        }
        if out.last().is_some_and(|l| l.looks_like(r)) {
            continue;
        }
        out.push(Run { at: to[i], ..*r });
    }
    if let Some(first) = out.first_mut() {
        first.at = 0;
    }
    out
}

/// The runs with the text from `from` to `to` in a colour. `len` is that
/// of the text.
pub(super) fn paint(runs: &[Run], len: u32, from: u32, to: u32, color: u32) -> Vec<Run> {
    let mut out = Vec::with_capacity(runs.len() + 2);
    for (i, r) in runs.iter().enumerate() {
        let end = runs.get(i + 1).map_or(len, |n| n.at.min(len));
        let (from, to) = (from.max(r.at), to.min(end));
        if from >= to {
            out.push(*r);
            continue;
        }
        if from > r.at {
            out.push(*r);
        }
        out.push(Run { at: from, color: Some(color), ..*r });
        if to < end {
            out.push(Run { at: to, ..*r });
        }
    }
    out
}

/// What has been painted: UTF-16 ranges and their colours.
pub(super) fn painted(runs: &[Run], len: u32) -> Vec<(u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32)> = Vec::new();
    for (i, r) in runs.iter().enumerate() {
        let (from, to) = (r.at, runs.get(i + 1).map_or(len, |n| n.at.min(len)));
        let Some(color) = r.color.filter(|_| from < to) else { continue };
        match out.last_mut() {
            Some(last) if last.1 == from && last.2 == color => last.1 = to,
            _ => out.push((from, to, color)),
        }
    }
    out
}

/// UTF-16 ranges of the new text to show as changed: whole words, and
/// the blanks between two of them.
pub(super) fn changed_words(old: &str, new: &str) -> Vec<(u32, u32)> {
    let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let at = offsets(&new);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for h in hunks(&old, &new, |c| c) {
        let (mut from, mut to) = (h.n0, h.n1);
        while from < to && new[from].is_whitespace() {
            from += 1;
        }
        while from < to && new[to - 1].is_whitespace() {
            to -= 1;
        }
        if from == to {
            continue;
        }
        match out.last_mut() {
            Some(last) if new[last.1..from].iter().all(|c| c.is_whitespace()) => last.1 = to,
            _ => out.push((from, to)),
        }
    }
    out.into_iter().map(|(a, b)| (at[a], at[b])).collect()
}

/// The value of `runs=`, or nothing if `char_shape=` says it all. What
/// is `changed` gets `mark/shape`: the mark's colour, else as `shape`.
/// What was painted keeps the colour it was given: `#RRGGBB/shape`.
/// `len` is that of the text.
pub(super) fn runs_attr(runs: &[Run], len: u32, changed: &[(u32, u32)], mark: Option<u32>) -> String {
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut push = |at: u32, shape: String| {
        if out.last().map_or(true, |l| l.1 != shape) {
            out.push((at, shape));
        }
    };
    for (i, r) in runs.iter().enumerate() {
        let end = runs.get(i + 1).map_or(u32::MAX, |n| n.at);
        let mut at = r.at;
        if let Some(color) = r.color {
            push(at, format!("#{color:06X}/{}", r.shape));
            continue;
        }
        for (from, to) in changed.iter().filter(|c| c.0 < end && c.1 > r.at) {
            let Some(mark) = mark else { break };
            let (from, to) = ((*from).max(r.at), (*to).min(end));
            if from > at {
                push(at, r.shape.to_string());
            }
            push(from, format!("{mark}/{}", r.shape));
            at = to;
        }
        if at < end.min(len) || at == r.at {
            push(at, r.shape.to_string());
        }
    }
    if out.len() < 2 && !out.iter().any(|r| r.1.contains('/')) {
        return String::new();
    }
    let runs: Vec<String> = out
        .iter()
        .map(|(at, s)| if *at == u32::MAX { format!("$:{s}") } else { format!("{at}:{s}") })
        .collect();
    runs.join("|")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    /// Bold is between `*`s; the same for the result.
    fn bold(old: &str, new: &str) -> String {
        let (mut text, mut runs) = (String::new(), vec![Run::new(0, 1)]);
        for (i, part) in old.split('*').enumerate() {
            if i > 0 {
                runs.push(Run::new(utf16_len(&text), 1 + (i % 2) as u32));
            }
            text.push_str(part);
        }
        let (old, new) = (chars(&text), chars(new));
        let h = narrow(&hunks(&old, &new, |c| c), &old, &new, |c| c);
        let runs = carry_runs(&runs, &old, &new, &h);
        let mut out = new.clone();
        for r in runs.iter().skip(1).rev() {
            out.insert(r.at as usize, '*');
        }
        if runs[0].shape == 2 {
            out.insert(0, '*');
        }
        out.into_iter().collect()
    }

    #[test]
    fn bold_stays_on_its_words() {
        assert_eq!(bold("온도를 *30분 앞서 예측*하고 끝", "온도를 60분 앞서 예측하고 끝"), "온도를 *60분 앞서 예측*하고 끝");
        // Before it, after it, and at its edges.
        assert_eq!(bold("가 나 *다 라* 마", "가 더 긴 말 나 다 라 마"), "가 더 긴 말 나 *다 라* 마");
        assert_eq!(bold("가 *나 다* 라", "가 나 다 새로운 라"), "가 *나 다* 새로운 라");
        assert_eq!(bold("총 *480,000*천원", "총 520,000천원"), "총 *520,000*천원");
        // Its words gone, it goes.
        assert_eq!(bold("가 *나* 다", "가 다"), "가 다");
        // Word for word, and with the greater part inside of one.
        assert_eq!(bold("*항목:* 내용", "제목: 새 글"), "*제목:* 새 글");
        assert_eq!(bold("가나*다*", "라마바"), "라마바");
        assert_eq!(bold("가*나다*", "라마바"), "*라마바*");
        assert_eq!(bold("가 *나*", ""), "");
    }

    #[test]
    fn whole_words_are_marked() {
        assert_eq!(changed_words("값 58,000 원", "값 98,000 원"), [(2, 8)]);
        assert_eq!(changed_words("가 다", "가 나 라 다"), [(2, 5)]);
        assert_eq!(changed_words("가 나 다", "가 다"), []);
        // Offsets are UTF-16.
        assert_eq!(changed_words("😀 가", "😀 나"), [(3, 4)]);
    }

    #[test]
    fn marked_runs_name_the_shape_under_them() {
        let runs = [Run::new(0, 1), Run::new(4, 5), Run::new(u32::MAX, 7)];
        assert_eq!(runs_attr(&runs, 9, &[(2, 6)], Some(9)), "0:1|2:9/1|4:9/5|6:5|$:7");
        assert_eq!(runs_attr(&runs, 9, &[], Some(9)), "0:1|4:5|$:7");
        assert_eq!(runs_attr(&runs, 9, &[(2, 6)], None), "0:1|4:5|$:7");
        assert_eq!(runs_attr(&runs[..1], 9, &[], Some(9)), "");
        assert_eq!(runs_attr(&runs[..1], 9, &[(0, 3)], Some(9)), "0:9/1|3:1");
        assert_eq!(runs_attr(&runs[..1], 3, &[(0, 3)], Some(9)), "0:9/1");
    }

    #[test]
    fn painted_runs_name_their_colour() {
        let runs = [Run::new(0, 1), Run::new(4, 5), Run::new(4, 6), Run::new(u32::MAX, 7)];
        let blue = paint(&runs, 9, 2, 6, 0xFF);
        assert_eq!(runs_attr(&blue, 9, &[], Some(9)), "0:1|2:#0000FF/1|4:5|4:#0000FF/6|6:6|$:7");
        assert_eq!(painted(&blue, 9), [(2, 6, 0xFF)]);
        // Over a part of it, and the mark leaves it alone.
        let two = paint(&paint(&runs[..1], 9, 2, 6, 0xFF), 9, 5, 9, 0xAA0000);
        assert_eq!(runs_attr(&two, 9, &[(0, 9)], Some(9)), "0:9/1|2:#0000FF/1|5:#AA0000/1");
        assert_eq!(painted(&two, 9), [(2, 5, 0xFF), (5, 9, 0xAA0000)]);
        assert_eq!(painted(&paint(&runs, 9, 9, 9, 0xFF), 9), []);
    }
}
