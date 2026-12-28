//! What an HWP5 paragraph holds besides text, tables, equations and
//! text boxes, put into the forms the HWPX side uses for it.
//!
//! Fields, automatic numbers, column definitions, notes, headers and
//! captions have no typed form in the IR. A HWPX source leaves them as
//! the XML they were written in; here the same XML is made from the
//! HWP5 records, so everything downstream has one form to carry. The
//! records themselves stay in place for the HWP5 writer.

use std::collections::HashMap;
use std::io::Cursor;

use hwp_transpiler_core::ir::{
    BinaryEntry, Control, ControlKind, InlineXml, Paragraph, Record, Section,
};
use image::ImageReader;

use super::streams::body_text::{parse_list, tag};
use super::streams::ctrl_header::display_code;
use super::streams::paragraph_text::{marks, Mark};
use crate::hwpx::section_writer::{entry_bin_id, escape_xml, list_xml};
use crate::hwpx::section_xml::picture_basics;
use crate::hwpx::shape;

/// Describe the objects of a section's paragraphs.
pub(crate) fn describe_section(paragraphs: &mut [Paragraph]) {
    describe(paragraphs, true);
    crate::xml_parts::drop_broken_fields(paragraphs);
}

/// `top`: these are the section's own paragraphs. Their column
/// definitions change the page and travel separately.
fn describe(paragraphs: &mut [Paragraph], top: bool) {
    // Fields still open: their id and the control id.
    let mut open: Vec<(u32, u32)> = Vec::new();
    for p in paragraphs {
        p.inline_xml = inline_xml(p, top, &mut open);
        describe_controls(p);
        for list in p.controls.iter_mut().flat_map(|c| c.kind.paragraph_lists_mut()) {
            describe(list, false);
        }
    }
}

fn inline_xml(p: &Paragraph, top: bool, open: &mut Vec<(u32, u32)>) -> Vec<InlineXml> {
    let Some(text) = p.raw_records.iter().find(|r| r.tag == tag::PARA_TEXT) else {
        return Vec::new();
    };
    let marks = marks(text);
    // Without a record for every mark there is no telling them apart.
    let paired = marks.iter().filter(|m| m.has_record).count() == p.controls.len();
    let records = control_records(p);
    let mut out = Vec::new();
    let mut k = 0;
    for Mark { at, code, has_record } in marks {
        let xml = if has_record {
            k += 1;
            match p.controls.get(k - 1) {
                Some(Control { kind: ControlKind::Unknown { code, data }, .. }) if paired => {
                    let own = records.get(k - 1).copied().unwrap_or(&[]);
                    control_xml(&display_code(code), data, own, top, open)
                }
                _ => None,
            }
        } else if code == 4 {
            open.pop().map(|(id, field)| {
                format!(r#"<hp:ctrl><hp:fieldEnd beginIDRef="{id}" fieldid="{field}"/></hp:ctrl>"#)
            })
        } else {
            None
        };
        out.extend(xml.map(|xml| InlineXml { at, xml, char_shape: None }));
    }
    out
}

/// The records of each control, its CTRL_HEADER first.
fn control_records(p: &Paragraph) -> Vec<&[Record]> {
    let level = p.raw_records.first().map_or(1, |r| r.level + 1);
    let starts: Vec<usize> = (0..p.raw_records.len())
        .filter(|&i| p.raw_records[i].tag == tag::CTRL_HEADER && p.raw_records[i].level == level)
        .collect();
    let ends = starts.iter().skip(1).copied().chain([p.raw_records.len()]);
    starts.iter().zip(ends).map(|(&from, to)| &p.raw_records[from..to]).collect()
}

/// The caption of a placed object: a list beside its other records.
/// What comes below them is the object's own text.
fn caption(records: &[Record]) -> Option<(&Record, Vec<Paragraph>)> {
    let level = records.first()?.level + 1;
    let at = records[1..]
        .iter()
        .take_while(|r| !matches!(r.tag, tag::SHAPE_COMPONENT | tag::TABLE))
        .position(|r| r.tag == tag::LIST_HEADER && r.level == level)?;
    let paragraphs = parse_list(&records[at + 1..]);
    (!paragraphs.is_empty()).then(|| (&records[at + 1], paragraphs))
}

fn described_list(mut paragraphs: Vec<Paragraph>) -> String {
    describe(&mut paragraphs, false);
    list_xml(&paragraphs)
}

fn describe_controls(p: &mut Paragraph) {
    let records: Vec<Vec<Record>> = control_records(p).iter().map(|r| r.to_vec()).collect();
    if records.len() != p.controls.len() {
        return;
    }
    for (c, records) in p.controls.iter_mut().zip(&records) {
        let caption = caption(records);
        match &mut c.kind {
            ControlKind::Picture(pic) => {
                let head = caption.as_ref().map(|(list, _)| shape::caption_from_hwp5(&list.data));
                if let Some(shell) = shape::picture_from_hwp5(records, pic.bin_id, head) {
                    // Its size before any rotation, as from HWPX; else
                    // the writer takes a turned picture for a resized one.
                    let (_, w, h) = picture_basics(&shell);
                    (pic.width_hwpu, pic.height_hwpu) = (w, h);
                    pic.shell = shell;
                    pic.caption = caption.map(|c| c.1).unwrap_or_default();
                }
            }
            ControlKind::Table(t) => {
                if let Some((list, paragraphs)) = caption {
                    let [open, close] = shape::caption_from_hwp5(&list.data);
                    t.extra_xml[0] = format!("{open}{}{close}", described_list(paragraphs));
                }
            }
            ControlKind::TextBox(b) => {
                if let (Some((list, paragraphs)), Some(last)) = (caption, b.shell.last_mut()) {
                    let [open, close] = shape::caption_from_hwp5(&list.data);
                    let xml = format!("{open}{}{close}", described_list(paragraphs));
                    if let Some(at) = shape::caption_place(last) {
                        last.insert_str(at, &xml);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Size the pictures whose record doesn't give the image's own size:
/// 75 units a pixel, to the nearest 60, as Hangul computes it. The crop
/// is measured in that size, so a wrong one squeezes a cropped picture.
pub(crate) fn size_pictures(sections: &mut [Section], bin_data: &[BinaryEntry]) {
    let sizes: HashMap<u16, (u32, u32)> = bin_data
        .iter()
        .filter_map(|e| {
            let reader = ImageReader::new(Cursor::new(&e.bytes)).with_guessed_format().ok()?;
            Some((entry_bin_id(e)?, reader.into_dimensions().ok()?))
        })
        .collect();
    fn walk(paragraphs: &mut [Paragraph], sizes: &HashMap<u16, (u32, u32)>) {
        for p in paragraphs {
            let records: Vec<bool> = control_records(p).iter().map(|r| sized(r)).collect();
            for (i, c) in p.controls.iter_mut().enumerate() {
                if let ControlKind::Picture(pic) = &mut c.kind {
                    let size = sizes.get(&pic.bin_id).filter(|_| records.get(i) == Some(&false));
                    if let Some(&(w, h)) = size {
                        let units = |px: u32| (((u64::from(px) * 75 + 30) / 60) * 60).to_string();
                        for (name, px) in [("dimwidth", w), ("dimheight", h)] {
                            shape::set_attr(&mut pic.shell, "hp:imgDim", name, |_| Some(units(px)));
                        }
                    }
                }
                for list in c.kind.paragraph_lists_mut() {
                    walk(list, sizes);
                }
            }
        }
    }
    for s in sections {
        walk(&mut s.paragraphs, &sizes);
    }
}

fn sized(records: &[Record]) -> bool {
    records
        .iter()
        .find(|r| r.tag == shape::SHAPE_COMPONENT_PICTURE)
        .is_some_and(|r| shape::image_size(&r.data).is_some())
}

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u8(&self, i: usize) -> u8 {
        self.0.get(i).copied().unwrap_or(0)
    }
    fn u16(&self, i: usize) -> u16 {
        u16::from_le_bytes([self.u8(i), self.u8(i + 1)])
    }
    fn u32(&self, i: usize) -> u32 {
        u32::from(self.u16(i)) | u32::from(self.u16(i + 2)) << 16
    }
    /// A WCHAR as attribute text, empty for 0.
    fn char(&self, i: usize) -> String {
        let c = char::from_u32(u32::from(self.u16(i))).filter(|c| *c >= ' ');
        c.map(|c| escape_xml(&c.to_string())).unwrap_or_default()
    }
}

/// `data` is the control header after the control id.
fn control_xml(
    code: &str,
    data: &[u8],
    records: &[Record],
    top: bool,
    open: &mut Vec<(u32, u32)>,
) -> Option<String> {
    const NUMBERS: [&str; 6] = ["PAGE", "FOOTNOTE", "ENDNOTE", "PICTURE", "TABLE", "EQUATION"];
    let d = Bytes(data);
    let kind = |v: u32| NUMBERS.get((v & 0xF) as usize).copied();
    let inner = match code {
        "cold" => return (!top).then(|| crate::hwpx::columns::to_xml(data)),
        "atno" => format!(
            concat!(
                r#"<hp:autoNum num="{}" numType="{}"><hp:autoNumFormat type="{}" userChar="{}" "#,
                r#"prefixChar="{}" suffixChar="{}" supscript="{}"/></hp:autoNum>"#,
            ),
            d.u16(4),
            kind(d.u32(0))?,
            shape::number_format(d.u32(0) >> 4),
            d.char(6),
            d.char(8),
            d.char(10),
            d.u32(0) >> 12 & 1,
        ),
        "nwno" => format!(r#"<hp:newNum num="{}" numType="{}"/>"#, d.u16(4), kind(d.u32(0))?),
        "pghd" => {
            let hide = |bit: u32| d.u32(0) >> bit & 1;
            format!(
                concat!(
                    r#"<hp:pageHiding hideHeader="{}" hideFooter="{}" hideMasterPage="{}" "#,
                    r#"hideBorder="{}" hideFill="{}" hidePageNum="{}"/>"#,
                ),
                hide(0), hide(1), hide(2), hide(3), hide(4), hide(5),
            )
        }
        "pgnp" => {
            const PLACES: [&str; 11] = [
                "NONE", "TOP_LEFT", "TOP_CENTER", "TOP_RIGHT", "BOTTOM_LEFT", "BOTTOM_CENTER",
                "BOTTOM_RIGHT", "OUTSIDE_TOP", "OUTSIDE_BOTTOM", "INSIDE_TOP", "INSIDE_BOTTOM",
            ];
            format!(
                r#"<hp:pageNum pos="{}" formatType="{}" sideChar="{}"/>"#,
                PLACES.get((d.u32(0) >> 8 & 0xF) as usize)?,
                shape::number_format(d.u32(0)),
                d.char(10),
            )
        }
        "head" | "foot" => {
            let (list, paragraphs) = caption(records)?;
            let name = if code == "head" { "header" } else { "footer" };
            let l = Bytes(&list.data);
            format!(
                r#"<hp:{name} id="{}" applyPageType="{}">{}{}</hp:subList></hp:{name}>"#,
                d.u32(4),
                ["BOTH", "EVEN", "ODD", "BOTH"][(d.u32(0) & 3) as usize],
                shape::sub_list(l.u32(4), l.u32(8), l.u32(12)),
                described_list(paragraphs),
            )
        }
        "fn  " | "en  " => {
            let (list, paragraphs) = caption(records)?;
            let name = if code == "fn  " { "footNote" } else { "endNote" };
            let decoration = |attr: &str, i: usize| match d.u16(i) {
                0 => String::new(),
                c => format!(r#" {attr}="{c}""#),
            };
            format!(
                r#"<hp:{name} number="{}"{}{} instId="{}">{}{}</hp:subList></hp:{name}>"#,
                d.u32(0),
                decoration("prefixChar", 4),
                decoration("suffixChar", 6),
                d.u32(12),
                shape::sub_list(Bytes(&list.data).u32(4), 0, 0),
                described_list(paragraphs),
            )
        }
        _ if code.starts_with('%') => field_begin(code, &d, open)?,
        _ => return None,
    };
    Some(format!("<hp:ctrl>{inner}</hp:ctrl>"))
}

/// Field start: u32 property, u8 further property, u16 length and the
/// command, u32 id.
fn field_begin(code: &str, d: &Bytes<'_>, open: &mut Vec<(u32, u32)>) -> Option<String> {
    let units: Vec<u16> = (0..d.u16(5) as usize).map(|i| d.u16(7 + 2 * i)).collect();
    let id = d.u32(7 + 2 * units.len());
    let field = code.bytes().fold(0u32, |v, b| v << 8 | u32::from(b));
    // Its end is in the text whatever becomes of the start.
    open.push((id, field));
    let kind = match code {
        "%dte" => "DATE",
        "%ddt" => "DOC_DATE",
        "%pat" => "PATH",
        "%bmk" => "BOOKMARK",
        "%mmg" => "MAILMERGE",
        "%xrf" => "CROSSREF",
        "%fmu" => "FORMULA",
        "%clk" => "CLICK_HERE",
        // Hancom's spelling.
        "%smr" => "SUMMERY",
        "%usr" => "USER_INFO",
        "%hlk" => "HYPERLINK",
        _ => return None,
    };
    let command = String::from_utf16_lossy(&units);
    let mut parameters = vec![("Command", command.clone())];
    match code {
        "%fmu" => {
            // =SUM(A1:A3)??%g,;;1,234
            let (formula, rest) = command.split_once("??").unwrap_or((&command, ""));
            let (format, result) = rest.split_once(";;").unwrap_or((rest, ""));
            parameters.push(("Formula", formula.into()));
            parameters.push(("ResultFormat", format.into()));
            parameters.push(("LastResult", result.into()));
        }
        "%hlk" => {
            // http\://example.com;1;0;0; with \ before : ; and itself.
            let mut path = String::new();
            let mut chars = command.chars();
            while let Some(c) = chars.next() {
                match c {
                    ';' => break,
                    '\\' => path.extend(chars.next()),
                    _ => path.push(c),
                }
            }
            let rest = chars.as_str();
            parameters.push(("Path", path));
            if rest == "1;0;0;" {
                parameters.push(("Category", "HWPHYPERLINK_TYPE_URL".into()));
                parameters.push(("TargetType", "HWPHYPERLINK_TARGET_BOOKMARK".into()));
                parameters.push(("DocOpenType", "HWPHYPERLINK_JUMP_CURRENTTAB".into()));
            }
        }
        _ => {}
    }
    let strings: String = parameters
        .iter()
        .map(|(name, v)| format!(r#"<hp:stringParam name="{name}">{}</hp:stringParam>"#, escape_xml(v)))
        .collect();
    Some(format!(
        concat!(
            r#"<hp:fieldBegin id="{id}" type="{kind}" name="" editable="{}" dirty="{}" zorder="-1" "#,
            r#"fieldid="{field}"><hp:parameters cnt="{}" name=""><hp:integerParam name="Prop">{}"#,
            r#"</hp:integerParam>{strings}</hp:parameters></hp:fieldBegin>"#,
        ),
        d.u32(0) & 1,
        d.u32(0) >> 15 & 1,
        parameters.len() + 1,
        d.u8(4),
        id = id,
        kind = kind,
        field = field,
        strings = strings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(tag: u16, level: u16, data: Vec<u8>) -> Record {
        Record { tag, level, data }
    }

    fn le(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// A control id as stored: back to front.
    fn id(code: &str) -> Vec<u8> {
        code.bytes().rev().collect()
    }

    fn header(code: &str, level: u16, data: &[u8]) -> Record {
        rec(tag::CTRL_HEADER, level, [id(code), data.to_vec()].concat())
    }

    /// PARA_HEADER and PARA_TEXT. `\u{1}` to `\u{1f}` stand for controls.
    fn text(level: u16, text: &str) -> Vec<Record> {
        let mut units: Vec<u16> = Vec::new();
        for u in text.encode_utf16() {
            units.push(u);
            if u < 32 {
                units.extend([0; 6]);
                units.push(u);
            }
        }
        units.push(13);
        let mut head = le(&[units.len() as u32]);
        head.resize(24, 0);
        vec![
            rec(tag::PARA_HEADER, level, head),
            rec(tag::PARA_TEXT, level + 1, units.iter().flat_map(|u| u.to_le_bytes()).collect()),
        ]
    }

    fn read(records: Vec<Record>) -> Paragraph {
        let list = [vec![rec(tag::LIST_HEADER, 0, vec![0; 22])], records].concat();
        let mut paragraphs = parse_list(&list);
        assert_eq!(paragraphs.len(), 1);
        describe_section(&mut paragraphs);
        paragraphs.remove(0)
    }

    fn number(level: u16, kind: u32, n: u16) -> Record {
        header("atno", level, &[le(&[kind]), n.to_le_bytes().to_vec(), vec![0; 6]].concat())
    }

    #[test]
    fn numbers_and_fields_keep_their_place() {
        let command: Vec<u8> =
            "=SUM(A1:A2)??%g,;;30".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let field = [
            vec![0; 5],
            (command.len() as u16 / 2).to_le_bytes().to_vec(),
            command,
            le(&[77]),
        ]
        .concat();
        let mut records = text(0, "표 \u{12}. \u{3}30\u{4}");
        records.push(number(1, 4, 2));
        records.push(header("%fmu", 1, &field));
        let p = read(records);
        let xml: Vec<&str> = p.inline_xml.iter().map(|x| x.xml.as_str()).collect();
        assert_eq!(xml.len(), 3, "{xml:?}");
        assert!(xml[0].contains(r#"<hp:autoNum num="2" numType="TABLE">"#), "{xml:?}");
        assert!(xml[1].contains(r#"<hp:fieldBegin id="77" type="FORMULA""#), "{xml:?}");
        assert!(xml[1].contains(r#"<hp:stringParam name="LastResult">30</hp:stringParam>"#), "{xml:?}");
        assert!(xml[2].contains(r#"<hp:fieldEnd beginIDRef="77""#), "{xml:?}");
        let at: Vec<_> = p.inline_xml.iter().map(|x| x.at).collect();
        // Each stands at its own mark, a character of the text.
        assert_eq!(at, [2, 5, 8]);
    }

    #[test]
    fn only_inner_columns_are_described_here() {
        let columns = [0; 12];
        assert!(control_xml("cold", &columns, &[], true, &mut Vec::new()).is_none());
        let xml = control_xml("cold", &columns, &[], false, &mut Vec::new()).unwrap();
        assert!(xml.contains("<hp:colPr "), "{xml}");
    }

    #[test]
    fn notes_and_headers_hold_their_paragraphs() {
        for (code, name) in [("fn  ", "footNote"), ("en  ", "endNote"), ("head", "header"), ("foot", "footer")] {
            let mut own = vec![header(code, 1, &le(&[1, 0, 0, 9])), rec(tag::LIST_HEADER, 2, vec![0; 16])];
            own.extend(text(2, "안의 글"));
            let xml = control_xml(code, &own[0].data[4..], &own, true, &mut Vec::new()).unwrap();
            assert!(xml.starts_with(&format!("<hp:ctrl><hp:{name} ")), "{xml}");
            assert!(xml.contains("<hp:t>안의 글</hp:t>"), "{xml}");
            assert!(xml.ends_with(&format!("</hp:subList></hp:{name}></hp:ctrl>")), "{xml}");
        }
    }

    /// A picture turned by 270°: 300 × 200 on the page, 200 × 300
    /// before that. Its record is too short to give the image's size.
    fn turned_picture() -> Vec<Record> {
        let mut component = [id("$pic"), id("$pic")].concat();
        component.extend(le(&[0, 0, 1 << 16, 2000, 3000, 200, 300, 0]));
        component.extend(270u16.to_le_bytes());
        component.extend(le(&[150, 100]));
        component.extend(1u16.to_le_bytes());
        for m in [[1., 0., 0., 0., 1., 0.], [0.1, 0., 0., 0., 0.1, 0.], [0., 1., 0., -1., 0., 0.]] {
            component.extend(m.iter().flat_map(|v: &f64| v.to_le_bytes()));
        }
        let mut picture = vec![0; 78];
        picture[71] = 1;
        let mut records = text(0, "\u{b}");
        records.push(header("gso ", 1, &le(&[1, 0, 0, 300, 200, 0, 0, 0, 5, 0, 0])));
        records.push(rec(tag::LIST_HEADER, 2, le(&[1, 0, 3, 8504, 850, 200])));
        records.extend(text(2, "그림 \u{12}"));
        records.push(number(3, 3, 1));
        records.push(rec(tag::SHAPE_COMPONENT, 2, component));
        records.push(rec(shape::SHAPE_COMPONENT_PICTURE, 3, picture));
        records
    }

    #[test]
    fn a_turned_picture_keeps_size_caption_and_image_size() {
        let p = read(turned_picture());
        let ControlKind::Picture(pic) = &p.controls[0].kind else { panic!("{:?}", p.controls) };
        // As the writer compares them.
        assert_eq!((pic.width_hwpu, pic.height_hwpu), (200, 300));
        let xml = pic.shell.concat();
        assert!(xml.contains(r#"<hp:curSz width="200" height="300"/>"#), "{xml}");
        assert!(xml.contains(r#"<hp:rotationInfo angle="270""#), "{xml}");
        assert!(xml.contains(r#"<hp:caption side="BOTTOM""#), "{xml}");
        assert_eq!(pic.caption.len(), 1);
        assert!(pic.caption[0].inline_xml[0].xml.contains(r#"numType="PICTURE""#));

        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(101, 50).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let image = BinaryEntry {
            id: "BIN0001.png".into(),
            mime: None,
            bytes: png.into_inner(),
        };
        let mut sections = vec![Section { paragraphs: vec![p], ..Section::default() }];
        size_pictures(&mut sections, &[image]);
        let ControlKind::Picture(pic) = &sections[0].paragraphs[0].controls[0].kind else { panic!() };
        // 101 × 75 = 7575 to the nearest 60; 50 × 75 = 3750, half-way.
        let xml = pic.shell.concat();
        assert!(xml.contains(r#"<hp:imgDim dimwidth="7560" dimheight="3780"/>"#), "{xml}");
    }
}
