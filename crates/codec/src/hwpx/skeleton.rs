//! Minimum-viable HWPX skeleton parts.
//!
//! Used by from-scratch construction paths (e.g. `md-to-hwpx`) where
//! the IR is built from a non-HWPX source and `unknown_streams` is
//! empty. Without these, the writer's output has only `mimetype` +
//! `Contents/section{N}.xml`, which our reader can re-read but most
//! HWPX viewers (Hancom Office / `@rhwp/editor` / hwplib) reject for
//! lacking the OCF rootfile manifest.
//!
//! `bundle_default_skeleton` injects each part only when not already
//! present, so this is safe to call on a doc that already came from
//! a real HWPX read.
//!
//! `Contents/header.xml` uses Start/End container form for
//! `<hh:paraProperties>` / `<hh:charProperties>` (rather than
//! self-closing with `itemCnt="0"`) so the surgical header rewriter's
//! container-end splice path can insert any IR-side shapes that
//! weren't yet present in the bundled skeleton.

use hwp_transpiler_core::ir::{BorderFill, FontFace, FontFaces, IrDocument};

/// Standard OCF container manifest pointing at the HWPX content
/// package.
pub const CONTAINER_XML: &[u8] = CONTAINER_XML_STR.as_bytes();
const CONTAINER_XML_STR: &str = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><ocf:container xmlns:ocf="urn:oasis:names:tc:opendocument:xmlns:container"><ocf:rootfiles><ocf:rootfile full-path="Contents/content.hpf" media-type="application/hwpml-package+xml"/></ocf:rootfiles></ocf:container>"##;

/// HWPX content-package manifest. Lists `header.xml` and a single
/// `section0.xml`. `BinData/*` items aren't enumerated — viewers
/// resolve those by explicit `binaryItemIDRef` from inside section
/// XML, not via the spine.
pub const CONTENT_HPF: &[u8] = CONTENT_HPF_STR.as_bytes();
const CONTENT_HPF_STR: &str = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><opf:package xmlns:opf="http://www.idpf.org/2007/opf/" version="" unique-identifier="" id=""><opf:metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><opf:meta name="creator" content="text">md-to-hwpx</opf:meta></opf:metadata><opf:manifest><opf:item id="header" href="Contents/header.xml" media-type="application/xml"/><opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/></opf:manifest><opf:spine><opf:itemref idref="section0" linear="yes"/></opf:spine></opf:package>"##;

/// Number of `<hh:borderFill>` entries the header skeleton ships
/// (id 0 = borderless, id 1 = solid 0.12 mm on all sides). The
/// section writer clamps dangling `borderFillIDRef`s against this
/// when the IR carries no border-fill table of its own — keep in
/// sync with `HEADER_XML_STR` below.
pub const SKELETON_BORDER_FILL_COUNT: usize = 2;

/// Header skeleton: namespaced root with empty containers ready to
/// receive shapes through the surgical rewriter. `<hh:beginNum>`
/// carries the customary "starts at 1" counters; the empty
/// containers preserve the order viewers expect (refList →
/// fontfaces / borderFills / charProperties / paraProperties).
pub const HEADER_XML: &[u8] = HEADER_XML_STR.as_bytes();
const HEADER_XML_STR: &str = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hh:head xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core" xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head" version="1.4" secCnt="1"><hh:beginNum page="1" footnote="1" endnote="1" pic="1" tbl="1" equation="1"/><hh:refList><hh:fontfaces><hh:fontface lang="HANGUL" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface><hh:fontface lang="LATIN" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface><hh:fontface lang="HANJA" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface><hh:fontface lang="JAPANESE" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface><hh:fontface lang="OTHER" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface><hh:fontface lang="SYMBOL" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface><hh:fontface lang="USER" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface></hh:fontfaces><hh:borderFills><hh:borderFill id="0" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/><hh:leftBorder type="NONE" width="0.1 mm" color="#000000"/><hh:rightBorder type="NONE" width="0.1 mm" color="#000000"/><hh:topBorder type="NONE" width="0.1 mm" color="#000000"/><hh:bottomBorder type="NONE" width="0.1 mm" color="#000000"/><hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/></hh:borderFill><hh:borderFill id="1" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/><hh:leftBorder type="SOLID" width="0.12 mm" color="#000000"/><hh:rightBorder type="SOLID" width="0.12 mm" color="#000000"/><hh:topBorder type="SOLID" width="0.12 mm" color="#000000"/><hh:bottomBorder type="SOLID" width="0.12 mm" color="#000000"/><hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/></hh:borderFill></hh:borderFills><hh:charProperties></hh:charProperties><hh:paraProperties></hh:paraProperties><hh:styles></hh:styles></hh:refList></hh:head>"##;

/// HWPX version stamp. Some viewers (notably mac HWP 2014) refuse
/// to open the package when this is missing — the spec calls it
/// optional but a bare-minimum stub keeps parity with Hancom-
/// authored archives.
///
/// `xmlVersion` has to be there and match the header's `version`:
/// readers take it as the cue for how lengths inside an `HwpUnitChar`
/// `<hp:switch>` are meant. Without it rhwp draws every paragraph
/// indent and margin at half size.
pub const VERSION_XML: &[u8] = VERSION_XML_STR.as_bytes();
const VERSION_XML_STR: &str = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hv:HCFVersion xmlns:hv="http://www.hancom.co.kr/hwpml/2011/version" tagetApplication="WORDPROC" major="5" minor="1" micro="0" buildNumber="0" xmlVersion="1.4"/>"##;

/// Document-level settings (zoom, view mode, …). Empty stub keeps
/// viewers from complaining about a missing settings.xml; mutations
/// can replace the entry verbatim later.
pub const SETTINGS_XML: &[u8] = SETTINGS_XML_STR.as_bytes();
const SETTINGS_XML_STR: &str = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><ha:HWPApplicationSetting xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app"/>"##;

/// Inject the default skeleton parts into `doc.unknown_streams` for
/// any path that hasn't already been provided. Idempotent: pre-
/// existing entries (e.g. from a real HWPX read) are preserved.
///
/// When `doc.doc_info.font_faces` is non-empty (HWP5-sourced docs
/// carry 17+ fonts per script), the bundled `Contents/header.xml`
/// gets its empty `<hh:fontfaces>` block substituted with one
/// derived from the IR — otherwise every `<hh:fontRef hangul="N">`
/// in section bodies references a slot that doesn't exist (the
/// skeleton ships a single `id="0"` placeholder), the viewer falls
/// back to its default font, and the rendered text uses the wrong
/// typeface for every glyph.
pub fn bundle_default_skeleton(doc: &mut IrDocument) {
    let entries: &[(&str, &[u8])] = &[
        ("META-INF/container.xml", CONTAINER_XML),
        ("Contents/content.hpf", CONTENT_HPF),
        ("Contents/header.xml", HEADER_XML),
        ("settings.xml", SETTINGS_XML),
        ("version.xml", VERSION_XML),
    ];
    for (path, bytes) in entries {
        doc.unknown_streams
            .entry((*path).to_string())
            .or_insert_with(|| bytes.to_vec());
    }

    // Substitute the bundled header's fontfaces block with one built
    // from the IR's actual fonts. Only runs when (a) the header is
    // exactly the bundled stub (so we don't perturb real HWPX
    // headers) and (b) the IR carries any font face entries.
    //
    // Same for border fills: section bodies reference them by the
    // source document's own 1-based ids, so the stub's two generic
    // entries must give way to the IR's table (slot 0 is the id-0
    // pad both readers insert, and is not written — Hancom's own
    // files start at id 1).
    if let Some(header) = doc.unknown_streams.get_mut("Contents/header.xml") {
        if header.as_slice() == HEADER_XML {
            let mut new = header.clone();
            if fontfaces_has_content(&doc.doc_info.font_faces) {
                new = substitute_fontfaces_in_header(&new, &doc.doc_info.font_faces);
            }
            if doc.doc_info.border_fills.len() > 1 {
                new = substitute_border_fills_in_header(&new, &doc.doc_info.border_fills);
            }
            if let Some(tabs) = tab_properties_xml(&doc.doc_info) {
                new = insert_before(&new, b"<hh:paraProperties", tabs.as_bytes());
            }
            if let Some(xml) = super::numbering::to_xml(&doc.doc_info) {
                new = insert_before(&new, b"<hh:paraProperties", xml.as_bytes());
            }
            *header = new;
        }
    }
}

/// `<hh:tabProperties>` built from the source's HWP5 `TAB_DEF`
/// records (tag 0x16: attr u32, count u32, then `pos u32, type u8,
/// leader u8, pad u16` per stop). Padded with empty entries so every
/// `ParaShape::tab_def_id` resolves — a dangling `tabPrIDRef` breaks
/// layout in Hangul 2014. `None` when the document has neither.
fn tab_properties_xml(info: &hwp_transpiler_core::ir::doc_info::DocInfo) -> Option<String> {
    const TAB_DEF: u16 = 0x0016;
    let defs: Vec<&[u8]> = info
        .raw_records
        .iter()
        .filter(|r| r.tag == TAB_DEF && r.data.len() >= 8)
        .map(|r| r.data.as_slice())
        .collect();
    let needed = info
        .para_shapes
        .iter()
        .map(|p| p.tab_def_id as usize + 1)
        .max()
        .unwrap_or(0);
    if defs.is_empty() && needed <= 1 {
        return None;
    }
    let count = defs.len().max(needed);
    let mut out = format!(r#"<hh:tabProperties itemCnt="{count}">"#);
    for id in 0..count {
        let data = defs.get(id).copied().unwrap_or(&[0u8; 8]);
        let attr = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let n = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let stops: Vec<&[u8]> = data[8..].chunks_exact(8).take(n).collect();
        out.push_str(&format!(
            r#"<hh:tabPr id="{id}" autoTabLeft="{}" autoTabRight="{}""#,
            attr & 1,
            (attr >> 1) & 1
        ));
        if stops.is_empty() {
            out.push_str("/>");
            continue;
        }
        out.push('>');
        for stop in stops {
            let pos = u32::from_le_bytes(stop[0..4].try_into().unwrap());
            let kind = match stop[4] {
                1 => "RIGHT",
                2 => "CENTER",
                3 => "DECIMAL",
                _ => "LEFT",
            };
            let leader = match stop[5] {
                0 => "NONE",
                1 => "SOLID",
                2 => "DOT",
                3 => "DASH",
                4 => "DASH_DOT",
                5 => "DASH_DOT_DOT",
                6 => "LONG_DASH",
                7 => "CIRCLE",
                _ => "SOLID",
            };
            // Same doubling convention as paragraph margins: the
            // 2016 case holds real HWPUNIT, the default the raw value.
            out.push_str(&format!(
                r#"<hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar"><hh:tabItem pos="{half}" type="{kind}" leader="{leader}" unit="HWPUNIT"/></hp:case><hp:default><hh:tabItem pos="{pos}" type="{kind}" leader="{leader}" unit="CHAR"/></hp:default></hp:switch>"#,
                half = pos / 2
            ));
        }
        out.push_str("</hh:tabPr>");
    }
    out.push_str("</hh:tabProperties>");
    Some(out)
}

/// `header` with `insert` placed right before the first `marker`;
/// unchanged when the marker is absent.
fn insert_before(header: &[u8], marker: &[u8], insert: &[u8]) -> Vec<u8> {
    match header.windows(marker.len()).position(|w| w == marker) {
        Some(at) => [&header[..at], insert, &header[at..]].concat(),
        None => header.to_vec(),
    }
}

/// Replace the stub's `<hh:borderFills>` block with the IR's fills,
/// each under its own id (`border_fills[id]`, skipping the slot-0 pad).
fn substitute_border_fills_in_header(header: &[u8], fills: &[BorderFill]) -> Vec<u8> {
    let (open, close) = (&b"<hh:borderFills>"[..], &b"</hh:borderFills>"[..]);
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let Some(start) = find(header, open) else {
        return header.to_vec();
    };
    let Some(len) = find(&header[start..], close) else {
        return header.to_vec();
    };
    let mut out = header[..start + open.len()].to_vec();
    for (id, fill) in fills.iter().enumerate().skip(1) {
        super::header_rewriter::emit_new_border_fill(id as u32, fill, &mut out);
    }
    out.extend_from_slice(&header[start + len..]);
    out
}

fn fontfaces_has_content(f: &FontFaces) -> bool {
    !f.hangul.is_empty()
        || !f.latin.is_empty()
        || !f.hanja.is_empty()
        || !f.japanese.is_empty()
        || !f.other.is_empty()
        || !f.symbol.is_empty()
        || !f.user.is_empty()
}

/// Replace the `<hh:fontfaces>...</hh:fontfaces>` span in `header`
/// with one populated from the IR's per-script font tables. Each
/// non-empty script lang gets its own `<hh:fontface lang="…"
/// fontCnt="N">` container with one `<hh:font id="i" face="…">`
/// child per IR entry. Empty scripts emit a single placeholder so
/// `<hh:fontRef ...="0">` references stay resolvable.
fn substitute_fontfaces_in_header(header: &[u8], fonts: &FontFaces) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(header) else {
        return header.to_vec();
    };
    let Some(open_pos) = text.find("<hh:fontfaces>") else {
        return header.to_vec();
    };
    let close_marker = "</hh:fontfaces>";
    let Some(close_pos) = text[open_pos..].find(close_marker) else {
        return header.to_vec();
    };
    let close_end = open_pos + close_pos + close_marker.len();

    let mut block = String::new();
    block.push_str("<hh:fontfaces>");
    for (lang, faces) in [
        ("HANGUL", &fonts.hangul),
        ("LATIN", &fonts.latin),
        ("HANJA", &fonts.hanja),
        ("JAPANESE", &fonts.japanese),
        ("OTHER", &fonts.other),
        ("SYMBOL", &fonts.symbol),
        ("USER", &fonts.user),
    ] {
        block.push_str(&render_fontface_lang(lang, faces));
    }
    block.push_str("</hh:fontfaces>");

    let mut out = Vec::with_capacity(text.len() + block.len());
    out.extend_from_slice(text[..open_pos].as_bytes());
    out.extend_from_slice(block.as_bytes());
    out.extend_from_slice(text[close_end..].as_bytes());
    out
}

fn render_fontface_lang(lang: &str, faces: &[FontFace]) -> String {
    if faces.is_empty() {
        // Always emit at least one placeholder per script so
        // `<hh:fontRef ...="0">` resolves regardless of which lang
        // a paragraph references.
        return format!(
            r#"<hh:fontface lang="{lang}" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface>"#
        );
    }
    let mut s = format!(r#"<hh:fontface lang="{lang}" fontCnt="{}">"#, faces.len());
    for (i, ff) in faces.iter().enumerate() {
        let face = xml_escape(&ff.name);
        // HWP5 FaceName property bits 0-1: 1 = TrueType, 2 = Hancom's
        // own HFT. Declaring an HFT face (HCI Poppy, 한양신명조 …) as
        // TTF sends Hancom looking for a system font that doesn't
        // exist, and every run in it falls back to the default face —
        // different glyph widths, different line breaks.
        let kind = |bits: u8| match bits & 3 {
            2 => "HFT",
            0 => "REP",
            _ => "TTF",
        };
        s.push_str(&format!(
            r#"<hh:font id="{i}" face="{face}" type="{ty}" isEmbedded="0">"#,
            ty = kind(ff.properties),
        ));
        if let Some(sub) = &ff.substitute {
            s.push_str(&format!(
                r#"<hh:substFont face="{}" type="{}" isEmbedded="0" binaryItemIDRef=""/>"#,
                xml_escape(&sub.name),
                kind(sub.kind),
            ));
        }
        // All 0xFF stands for "not known": say nothing instead.
        if let Some(t) = ff.type_info.as_ref().filter(|t| t.family != 0xFF) {
            let family = match t.family {
                1 => "FCAT_MYUNGJO",
                2 => "FCAT_GOTHIC",
                3 => "FCAT_SSERIF",
                4 => "FCAT_BRUSHSCRIPT",
                5 => "FCAT_DECORATIVE",
                6 => "FCAT_NONRECTMJ",
                7 => "FCAT_NONRECTGT",
                _ => "FCAT_UNKNOWN",
            };
            s.push_str(&format!(
                r#"<hh:typeInfo familyType="{family}" weight="{}" proportion="{}" contrast="{}" strokeVariation="{}" armStyle="{}" letterform="{}" midline="{}" xHeight="{}"/>"#,
                t.weight, t.proportion, t.contrast, t.stroke_variation,
                t.arm_style, t.letterform, t.midline, t.x_height,
            ));
        }
        s.push_str("</hh:font>");
    }
    s.push_str("</hh:fontface>");
    s
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_added_when_streams_empty() {
        let mut doc = IrDocument::default();
        bundle_default_skeleton(&mut doc);
        assert!(doc.unknown_streams.contains_key("META-INF/container.xml"));
        assert!(doc.unknown_streams.contains_key("Contents/content.hpf"));
        assert!(doc.unknown_streams.contains_key("Contents/header.xml"));
    }

    #[test]
    fn existing_entries_are_not_overwritten() {
        let mut doc = IrDocument::default();
        doc.unknown_streams
            .insert("Contents/header.xml".into(), b"<custom/>".to_vec());
        bundle_default_skeleton(&mut doc);
        assert_eq!(
            doc.unknown_streams["Contents/header.xml"],
            b"<custom/>"
        );
    }
}
