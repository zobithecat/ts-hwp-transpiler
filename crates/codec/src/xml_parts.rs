//! HWPX fragments without a typed form, for the LLM Markdown.
//!
//! The body names each by a short key made from its content; the
//! fragments themselves go into one `XML_PARTS` record of the assets
//! block. Without that block (text-only export) they are lost, and the
//! importer drops the keys.

use std::collections::{BTreeMap, HashSet};

use hwp_transpiler_core::ir::{ControlKind, Paragraph, Section};

use crate::inline_objects::{caption_text, walk, walk_mut};

pub(crate) type Parts = BTreeMap<String, String>;

/// FNV-1a, 48 bits of it: a document has thousands of parts at most.
pub(crate) fn key(xml: &str) -> String {
    let hash = xml.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{:012x}", hash >> 16)
}

/// Several strings as one part. NUL can't occur in XML.
pub(crate) fn join(pieces: &[String]) -> String {
    pieces.join("\0")
}

/// Every part the document's records name.
pub(crate) fn collect(sections: &[Section]) -> Parts {
    let mut parts = Parts::new();
    let mut add = |xml: String| parts.insert(key(&xml), xml);
    for section in sections {
        walk(&section.paragraphs, &mut |p| {
            for x in &p.inline_xml {
                add(x.xml.clone());
            }
            for c in &p.controls {
                match &c.kind {
                    ControlKind::Table(t) if t.extra_xml.iter().any(|x| !x.is_empty()) => {
                        add(join(&t.extra_xml));
                    }
                    ControlKind::Picture(pic) if !pic.shell.is_empty() => {
                        add(join(&pic.shell));
                    }
                    _ => {}
                }
            }
        });
    }
    parts
}

/// Put the parts back where the importer left their keys.
pub(crate) fn resolve(paragraphs: &mut [Paragraph], parts: &Parts) {
    let pieces = |key: &str| -> Option<Vec<String>> {
        Some(parts.get(key)?.split('\0').map(str::to_string).collect())
    };
    walk_mut(paragraphs, &mut |p| {
        p.inline_xml.retain_mut(|x| match parts.get(&x.xml) {
            Some(xml) => {
                x.xml = xml.clone();
                true
            }
            None => false,
        });
        for c in &mut p.controls {
            match &mut c.kind {
                ControlKind::Table(t) => {
                    t.extra_xml = pieces(&t.extra_xml[0])
                        .and_then(|v| v.try_into().ok())
                        .unwrap_or_default();
                }
                ControlKind::Picture(pic) => {
                    pic.shell = pic.shell.first().and_then(|k| pieces(k)).unwrap_or_default();
                    // The record gives whole millimetres. Unless they
                    // were edited, the exact size is the shell's.
                    let mm = crate::export::hwpunit_to_mm;
                    let (_, w, h) = crate::hwpx::section_xml::picture_basics(&pic.shell);
                    if mm(w) == mm(pic.width_hwpu) && w > 0 {
                        pic.width_hwpu = w;
                    }
                    if mm(h) == mm(pic.height_hwpu) && h > 0 {
                        pic.height_hwpu = h;
                    }
                }
                _ => {}
            }
        }
    });
    drop_broken_fields(paragraphs);
    // Captions are read from their paragraphs, so once those are whole.
    walk_mut(paragraphs, &mut |p| {
        for c in &mut p.controls {
            if let ControlKind::Picture(pic) = &c.kind {
                c.caption_text = caption_text(&pic.caption);
            }
        }
    });
}

/// A field opens in one place and closes in another. An edit that took
/// out one end takes the other with it.
pub(crate) fn drop_broken_fields(paragraphs: &mut [Paragraph]) {
    fn id<'a>(xml: &'a str, tag: &str, attr: &str) -> Option<&'a str> {
        let element = xml.split_once(tag)?.1.split('>').next()?;
        element.split_once(attr)?.1.split('"').next()
    }
    let begin = |xml: &str| id(xml, "<hp:ctrl><hp:fieldBegin ", "id=\"").map(str::to_string);
    let end = |xml: &str| id(xml, "<hp:ctrl><hp:fieldEnd ", "beginIDRef=\"").map(str::to_string);
    let (mut begins, mut ends) = (HashSet::new(), HashSet::new());
    walk(paragraphs, &mut |p| {
        begins.extend(p.inline_xml.iter().filter_map(|x| begin(&x.xml)));
        ends.extend(p.inline_xml.iter().filter_map(|x| end(&x.xml)));
    });
    walk_mut(paragraphs, &mut |p| {
        p.inline_xml.retain(|x| {
            begin(&x.xml).is_none_or(|id| ends.contains(&id))
                && end(&x.xml).is_none_or(|id| begins.contains(&id))
        })
    });
}
