//! Paragraph numbering and bullets of a HWP5 source, for the HWPX header.

use hwp_transpiler_core::ir::doc_info::DocInfo;
use hwp_transpiler_core::ir::{IrDocument, ParaShape};

use super::section_writer::escape_xml;
use super::shape::number_format;

const NUMBERING: u16 = 0x0017;
const BULLET: u16 = 0x0018;
const PARA_SHAPE: u16 = 0x0019;

fn records(info: &DocInfo, tag: u16) -> impl Iterator<Item = &[u8]> {
    info.raw_records.iter().filter(move |r| r.tag == tag).map(|r| r.data.as_slice())
}

/// `<hh:numberings>` and `<hh:bullets>`; `None` when there are neither.
/// Both count from 1.
pub(crate) fn to_xml(info: &DocInfo) -> Option<String> {
    let list = |tag: u16, name: &str, one: &dyn Fn(usize, &[u8]) -> String| {
        let all: Vec<String> = records(info, tag).enumerate().map(|(i, d)| one(i + 1, d)).collect();
        if all.is_empty() {
            return String::new();
        }
        format!(r#"<hh:{name} itemCnt="{}">{}</hh:{name}>"#, all.len(), all.concat())
    };
    let xml = list(NUMBERING, "numberings", &numbering) + &list(BULLET, "bullets", &bullet);
    (!xml.is_empty()).then_some(xml)
}

/// Reads a record front to back; `None` past its end.
struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn u16(&mut self) -> Option<u16> {
        let (v, rest) = self.0.split_first_chunk::<2>()?;
        self.0 = rest;
        Some(u16::from_le_bytes(*v))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from(self.u16()?) | u32::from(self.u16()?) << 16)
    }
}

/// What precedes a numbered or bulleted paragraph.
struct Head {
    property: u32,
    width: i16,
    offset: i16,
    char_shape: u32,
}

impl Head {
    fn read(c: &mut Cursor<'_>) -> Option<Self> {
        Some(Self {
            property: c.u32()?,
            width: c.u16()? as i16,
            offset: c.u16()? as i16,
            char_shape: c.u32()?,
        })
    }

    /// Property: bits 0-1 alignment, 2 width of the actual number, 3
    /// automatic indent, 4 offset is a length, 5-8 number format.
    fn attrs(&self, level: usize) -> String {
        let p = self.property;
        format!(
            concat!(
                r#"level="{level}" align="{}" useInstWidth="{}" autoIndent="{}" widthAdjust="{}" "#,
                r#"textOffsetType="{}" textOffset="{}" numFormat="{}" charPrIDRef="{}" checkable="{}""#,
            ),
            ["LEFT", "CENTER", "RIGHT", "LEFT"][(p & 3) as usize],
            p >> 2 & 1,
            p >> 3 & 1,
            self.width,
            if p >> 4 & 1 == 0 { "PERCENT" } else { "HWPUNIT" },
            self.offset,
            number_format(p >> 5 & 0xF),
            self.char_shape,
            // Not a flag of its own in HWP5: Hangul reads it off the
            // lowest format bit.
            p >> 5 & 1,
            level = level,
        )
    }
}

/// Seven levels of head and format string, u16 first number of the
/// outline, a first number per level; since 5.1 the same again for
/// levels 8 to 10.
fn numbering(id: usize, data: &[u8]) -> String {
    let mut c = Cursor(data);
    let mut levels: Vec<(Head, String)> = Vec::new();
    let mut starts: Vec<u32> = Vec::new();
    let mut start = 1;
    let mut read = |count: usize, outer: bool| -> Option<()> {
        for _ in 0..count {
            let head = Head::read(&mut c)?;
            let n = c.u16()?;
            let units: Vec<u16> = (0..n).map(|_| c.u16()).collect::<Option<_>>()?;
            levels.push((head, String::from_utf16_lossy(&units)));
        }
        if outer {
            start = c.u16()?;
        }
        for _ in 0..count {
            starts.push(c.u32()?);
        }
        Some(())
    };
    if read(7, true).is_some() {
        read(3, false);
    }
    let heads: String = levels
        .iter()
        .enumerate()
        .map(|(i, (head, format))| {
            let first = starts.get(i).copied().unwrap_or(1);
            let attrs = head.attrs(i + 1);
            match format.as_str() {
                "" => format!(r#"<hh:paraHead start="{first}" {attrs}/>"#),
                f => format!(r#"<hh:paraHead start="{first}" {attrs}>{}</hh:paraHead>"#, escape_xml(f)),
            }
        })
        .collect();
    format!(r#"<hh:numbering id="{id}" start="{start}">{heads}</hh:numbering>"#)
}

/// Head, u16 bullet character, i32 image (its picture is not carried).
fn bullet(id: usize, data: &[u8]) -> String {
    let mut c = Cursor(data);
    let head = Head::read(&mut c);
    let char = c.u16().and_then(|u| char::from_u32(u32::from(u))).filter(|c| *c >= ' ');
    let char = char.unwrap_or('\u{2022}').to_string();
    let head = head.map(|h| format!("<hh:paraHead {}/>", h.attrs(0))).unwrap_or_default();
    format!(r#"<hh:bullet id="{id}" char="{}" useImage="0">{head}</hh:bullet>"#, escape_xml(&char))
}

/// Numberings the written header will define.
pub(crate) fn count(doc: &IrDocument) -> usize {
    let source = doc.unknown_streams.get("Contents/header.xml").map_or(0, |xml| {
        String::from_utf8_lossy(xml).matches("<hh:numbering ").count()
    });
    source.max(records(&doc.doc_info, NUMBERING).count())
}

/// `<hh:heading>` of paragraph shape `id`. Never a reference to a
/// definition that isn't there.
pub(crate) fn heading(info: &DocInfo, id: u32, shape: &ParaShape) -> String {
    let count = |tag: u16| records(info, tag).count();
    let target = usize::from(shape.heading_id);
    let exists = |tag: u16| target > 0 && target <= count(tag);
    let kind = match shape.attribute >> 23 & 3 {
        1 if count(NUMBERING) > 0 => "OUTLINE",
        2 if exists(NUMBERING) => "NUMBER",
        3 if exists(BULLET) => "BULLET",
        _ => return r#"<hh:heading type="NONE" idRef="0" level="0"/>"#.into(),
    };
    // Three bits hold levels 1 to 7. The record's tail has them all.
    let level = records(info, PARA_SHAPE)
        .nth(id as usize)
        .and_then(|d| d.get(54..58))
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .filter(|l| (7..10).contains(l))
        .unwrap_or(u32::from(shape.heading_level()));
    format!(r#"<hh:heading type="{kind}" idRef="{target}" level="{level}"/>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hwp_transpiler_core::ir::Record;

    fn head(property: u32) -> Vec<u8> {
        let mut d = property.to_le_bytes().to_vec();
        d.extend([0, 0, 50, 0]);
        d.extend(u32::MAX.to_le_bytes());
        d
    }

    /// Seven levels; the first is "^1." in Hangul syllables.
    fn numbering_record() -> Vec<u8> {
        let mut d = Vec::new();
        for level in 0..7 {
            d.extend(head(if level == 0 { 0b1100 | 8 << 5 } else { 0 }));
            let format: Vec<u16> = if level == 0 { "^1.".encode_utf16().collect() } else { vec![] };
            d.extend((format.len() as u16).to_le_bytes());
            d.extend(format.iter().flat_map(|u| u.to_le_bytes()));
        }
        d.extend([3, 0]);
        for level in 1..=7u32 {
            d.extend(level.to_le_bytes());
        }
        d
    }

    fn info() -> DocInfo {
        let mut bullet = head(0b1100);
        bullet.extend(u32::from('◆').to_le_bytes());
        let record = |tag, data| Record { tag, level: 0, data };
        DocInfo {
            raw_records: vec![record(NUMBERING, numbering_record()), record(BULLET, bullet)],
            ..DocInfo::default()
        }
    }

    #[test]
    fn numberings_and_bullets_are_written_out() {
        let xml = to_xml(&info()).unwrap();
        assert!(xml.starts_with(concat!(
            r#"<hh:numberings itemCnt="1"><hh:numbering id="1" start="3">"#,
            r#"<hh:paraHead start="1" level="1" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" "#,
            r#"textOffsetType="PERCENT" textOffset="50" numFormat="HANGUL_SYLLABLE" "#,
            r#"charPrIDRef="4294967295" checkable="0">^1.</hh:paraHead>"#,
        )), "{xml}");
        assert_eq!(xml.matches("<hh:paraHead start=").count(), 7);
        assert!(xml.contains(r#"<hh:bullets itemCnt="1"><hh:bullet id="1" char="◆" useImage="0">"#));
        assert_eq!(to_xml(&DocInfo::default()), None);
    }

    #[test]
    fn a_cut_record_does_not_panic() {
        let full = numbering_record();
        for n in 0..full.len() {
            numbering(1, &full[..n]);
            bullet(1, &full[..n]);
        }
    }

    #[test]
    fn headings_refer_to_what_exists() {
        let shape = |kind: u32, heading_id| ParaShape {
            attribute: kind << 23 | 2 << 25,
            heading_id,
            ..ParaShape::default()
        };
        let of = |kind, id| heading(&info(), 0, &shape(kind, id));
        assert_eq!(of(2, 1), r#"<hh:heading type="NUMBER" idRef="1" level="2"/>"#);
        assert_eq!(of(3, 1), r#"<hh:heading type="BULLET" idRef="1" level="2"/>"#);
        assert_eq!(of(1, 0), r#"<hh:heading type="OUTLINE" idRef="0" level="2"/>"#);
        for (kind, id) in [(0, 1), (2, 2), (3, 0)] {
            assert_eq!(of(kind, id), r#"<hh:heading type="NONE" idRef="0" level="0"/>"#);
        }
    }
}
