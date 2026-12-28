//! Column definitions: HWP5's `cold` control ↔ HWPX `<hp:colPr>`.
//!
//! The IR keeps one as `ControlKind::Unknown` holding the HWP5 payload
//! whatever the source, so there is a single form to carry around.
//!
//! ```text
//! u16  attribute   bits 0-1 kind, 2-9 column count, 10-11 direction,
//!                  12 all columns equally wide
//! equally wide:    u16 gap, u16 attribute (high half)
//! otherwise:       u16 attribute (high half), count × (u16 width, u16 gap)
//! u8 line type, u8 line width, u32 line colour
//! ```
//!
//! The spec (table 138) describes the second form differently; this is
//! what rhwp reads and writes.

use hwp_transpiler_core::ir::{Control, ControlKind, Paragraph, Section};

const CODE: [u8; 4] = *b"dloc";
const KINDS: [&str; 3] = ["NEWSPAPER", "BALANCED_NEWSPAPER", "PARALLEL"];
const LAYOUTS: [&str; 3] = ["LEFT", "RIGHT", "MIRROR"];
const LINES: [&str; 12] = [
    "NONE", "SOLID", "DOT", "DASH", "DASH_DOT", "DASH_DOT_DOT", "LONG_DASH", "CIRCLE",
    "DOUBLE_SLIM", "SLIM_THICK", "THICK_SLIM", "SLIM_THICK_SLIM",
];
const WIDTHS_MM: [&str; 16] = [
    "0.1", "0.12", "0.15", "0.2", "0.25", "0.3", "0.4", "0.5", "0.6", "0.7", "1.0", "1.5", "2.0",
    "3.0", "4.0", "5.0",
];

/// `<hp:ctrl>` for a one-column body.
pub(crate) const SINGLE: &str = r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="1" sameSz="1" sameGap="0"/></hp:ctrl>"#;

pub(crate) fn line_type(v: u8) -> &'static str {
    LINES.get(v as usize).copied().unwrap_or("SOLID")
}

pub(crate) fn line_width(v: u8) -> &'static str {
    WIDTHS_MM.get(v as usize).copied().unwrap_or("0.12")
}

pub(crate) fn control(data: Vec<u8>) -> Control {
    Control { kind: ControlKind::Unknown { code: CODE, data }, caption_text: None }
}

pub(crate) fn definition(c: &Control) -> Option<&[u8]> {
    match &c.kind {
        ControlKind::Unknown { code, data } if *code == CODE => Some(data),
        _ => None,
    }
}

/// Column definitions paragraph `index` carries itself. The section's
/// opening one travels with its `secPr`, so where that is made from
/// HWP5 records the first paragraph's first definition is left out.
pub(crate) fn own_definitions(section: &Section, index: usize) -> Vec<&[u8]> {
    let in_prolog = index == 0
        && section.sec_pr_xml.is_none()
        && super::section_writer::sec_pr_from_hwp5_records(section).is_some();
    section.paragraphs[index]
        .controls
        .iter()
        .filter_map(definition)
        .skip(in_prolog as usize)
        .collect()
}

/// Columns a definition lays out, at least 1.
pub(crate) fn count(data: &[u8]) -> u32 {
    let attr = data.get(..2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
    u32::from(attr >> 2 & 0xFF).max(1)
}

/// Columns the section opens with.
pub(crate) fn opening_count(section: &Section) -> u32 {
    if let Some(xml) = &section.sec_pr_xml {
        return xml
            .split_once("colCount=\"")
            .and_then(|(_, rest)| rest.split('"').next()?.parse().ok())
            .unwrap_or(1)
            .max(1);
    }
    section.paragraphs.first().and_then(last_count).unwrap_or(1)
}

/// Columns in effect after `para`, when it defines them.
pub(crate) fn last_count(para: &Paragraph) -> Option<u32> {
    para.controls.iter().filter_map(definition).last().map(count)
}

pub(crate) fn to_xml(data: &[u8]) -> String {
    let u16_at = |i: usize| {
        data.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
    };
    let attr = u16_at(0);
    let n = count(data) as usize;
    let same = n < 2 || attr >> 12 & 1 != 0;
    let line_at = if same { 6 } else { 4 + 4 * n };
    let name = |names: &[&'static str], i: u16| names.get(i as usize).copied().unwrap_or(names[0]);
    let mut children = String::new();
    if let Some([line, width, r, g, b, ..]) = data.get(line_at..) {
        if *line != 0 {
            children.push_str(&format!(
                r##"<hp:colLine type="{}" width="{} mm" color="#{r:02X}{g:02X}{b:02X}"/>"##,
                line_type(*line),
                line_width(*width),
            ));
        }
    }
    if !same {
        for i in 0..n {
            children.push_str(&format!(
                r#"<hp:colSz width="{}" gap="{}"/>"#,
                u16_at(4 + 4 * i),
                u16_at(6 + 4 * i)
            ));
        }
    }
    let open = format!(
        r#"<hp:colPr id="" type="{}" layout="{}" colCount="{n}" sameSz="{}" sameGap="{}""#,
        name(&KINDS, attr & 3),
        name(&LAYOUTS, attr >> 10 & 3),
        same as u8,
        if same { u16_at(2) } else { 0 },
    );
    if children.is_empty() {
        format!("<hp:ctrl>{open}/></hp:ctrl>")
    } else {
        format!("<hp:ctrl>{open}>{children}</hp:colPr></hp:ctrl>")
    }
}

/// The attributes of a `<hp:colPr>` and its children, as read.
#[derive(Default)]
pub(crate) struct ColPr {
    pub kind: String,
    pub layout: String,
    pub count: u32,
    pub same_size: bool,
    pub gap: u32,
    /// `(type, width, colour)` attributes of `<hp:colLine>`.
    pub line: Option<(String, String, String)>,
    /// `(width, gap)` of each `<hp:colSz>`.
    pub sizes: Vec<(u32, u32)>,
}

impl ColPr {
    pub fn to_hwp5(&self) -> Vec<u8> {
        let index = |names: &[&str], v: &str| names.iter().position(|n| *n == v).unwrap_or(0);
        let n = self.count.clamp(1, 255) as usize;
        let same = self.same_size || n < 2;
        let attr = index(&KINDS, &self.kind)
            | n << 2
            | index(&LAYOUTS, &self.layout) << 10
            | (same as usize) << 12;
        let mut out = (attr as u16).to_le_bytes().to_vec();
        if same {
            out.extend((self.gap as u16).to_le_bytes());
            out.extend([0, 0]);
        } else {
            out.extend([0, 0]);
            for i in 0..n {
                let (width, gap) = self.sizes.get(i).copied().unwrap_or_default();
                out.extend((width as u16).to_le_bytes());
                out.extend((gap as u16).to_le_bytes());
            }
        }
        match &self.line {
            Some((kind, width, color)) => {
                let width = width.trim_end_matches("mm").trim();
                let rgb = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0);
                out.extend([index(&LINES, kind) as u8, index(&WIDTHS_MM, width) as u8]);
                out.extend([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 0]);
            }
            None => out.extend([0; 6]),
        }
        out
    }
}

pub(crate) fn encode(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn decode(hex: &str) -> Option<Vec<u8>> {
    let hex = hex.is_ascii().then_some(hex).filter(|h| h.len() % 2 == 0 && h.len() >= 4)?;
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_columns() {
        // news.hwp of the readasoft samples.
        let data = decode("0810dc080000000000000000").unwrap();
        assert_eq!(count(&data), 2);
        assert_eq!(
            to_xml(&data),
            r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="2" sameSz="1" sameGap="2268"/></hp:ctrl>"#
        );
        assert_eq!(to_xml(&decode("041000000000000000000000").unwrap()), SINGLE);
    }

    #[test]
    fn unequal_columns_with_a_line() {
        // As rhwp writes this colPr, but for the line type: Hangul
        // calls 3 what rhwp calls 2.
        let data = decode("080000002823e803983a00000306ff000000").unwrap();
        let col = ColPr {
            kind: "NEWSPAPER".into(),
            layout: "LEFT".into(),
            count: 2,
            line: Some(("DASH".into(), "0.4 mm".into(), "#FF0000".into())),
            sizes: vec![(9000, 1000), (15000, 0)],
            ..ColPr::default()
        };
        assert_eq!(encode(&col.to_hwp5()), encode(&data));
        assert_eq!(
            to_xml(&data),
            concat!(
                r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="2" sameSz="0" sameGap="0">"#,
                r##"<hp:colLine type="DASH" width="0.4 mm" color="#FF0000"/>"##,
                r#"<hp:colSz width="9000" gap="1000"/><hp:colSz width="15000" gap="0"/></hp:colPr></hp:ctrl>"#
            )
        );
    }

    #[test]
    fn short_data_is_one_column() {
        assert_eq!(to_xml(&[]), SINGLE);
        assert_eq!(to_xml(&[0x08, 0x00, 0x00]).matches("colSz").count(), 2);
    }
}
