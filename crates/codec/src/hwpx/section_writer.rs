//! IR [`Section`] → `Contents/section{N}.xml` serializer.
//!
//! Roundtrip is **structural**, not byte-equal: the reader throws
//! away layout details it doesn't care about (linesegarrays,
//! positional metadata on tables, style refs not captured), so the
//! writer can't reproduce the exact original bytes even for an
//! untouched doc. The goal is "emit a file any HWPX viewer will
//! open", which the emitted structure meets.
//!
//! Emitted tree, minimum shape per element:
//!
//!   <hs:sec xmlns:hp="…" xmlns:hs="…" xmlns:hc="…">
//!     <hp:p id="{n}" paraPrIDRef="0" styleIDRef="0"
//!           pageBreak="0" columnBreak="0" merged="0">
//!       <hp:run charPrIDRef="{cs}">
//!         <hp:t>text</hp:t>
//!         <hp:lineBreak/>              (on embedded '\n')
//!         <hp:tbl rowCnt colCnt …>…</hp:tbl>
//!       </hp:run>
//!     </hp:p>
//!   </hs:sec>
//!
//! Style refs default to 0 because our reader never captured
//! paraPrIDRef; char_shape_runs that survived round-trip do reach
//! the output here. Tables carry enough attributes for viewers to
//! accept them (`zOrder`, `numberingType`, `textWrap`, …) defaulted
//! to the values we've observed in Hancom-written fixtures.

use std::collections::HashMap;

use hwp_transpiler_core::ir::{
    BinaryEntry, CharShapeRun, ControlKind, IrDocument, IrError, Paragraph, PictureControl,
    Section, TableCell, TableControl, TextBoxControl,
};

/// Bin-id → manifest item stem lookup. Built once at write start
/// from `doc.bin_data` so `<hc:img binaryItemIDRef="...">` can
/// reference the same id the manifest registers (`BIN0001`,
/// `image1`, …) regardless of source format. Without this every
/// picture got `image{N}` regardless of the actual BinData filename
/// — fine for HWPX-sourced docs (their files ARE `imageN.png`)
/// but breaks HWP5-sourced ones (`BIN000N.png`).
type BinLookup = HashMap<u16, String>;

/// Namespace declarations that go on the root `<hs:sec>`: the set
/// Hancom writes, since XML kept from the source may use any of them.
const NS_DECL: &str = concat!(
    r#"xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" "#,
    r#"xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" "#,
    r#"xmlns:hp10="http://www.hancom.co.kr/hwpml/2016/paragraph" "#,
    r#"xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" "#,
    r#"xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core" "#,
    r#"xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head" "#,
    r#"xmlns:hhs="http://www.hancom.co.kr/hwpml/2011/history" "#,
    r#"xmlns:hm="http://www.hancom.co.kr/hwpml/2011/master-page" "#,
    r#"xmlns:hpf="http://www.hancom.co.kr/schema/2011/hpf" "#,
    r#"xmlns:dc="http://purl.org/dc/elements/1.1/" "#,
    r#"xmlns:opf="http://www.idpf.org/2007/opf/" "#,
    r#"xmlns:ooxmlchart="http://www.hancom.co.kr/hwpml/2016/ooxmlchart" "#,
    r#"xmlns:hwpunitchar="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar" "#,
    r#"xmlns:epub="http://www.idpf.org/2007/ops" "#,
    r#"xmlns:config="urn:oasis:names:tc:opendocument:xmlns:config:1.0""#,
);

/// Valid id ranges for the header collections the written archive
/// will carry. A `charPrIDRef` / `paraPrIDRef` / `borderFillIDRef`
/// at or beyond its bound references a header entry that won't
/// exist in the output — HWP 2014's parser breaks layout on such
/// dangling refs (observed: footer-less Markdown re-imports carry
/// the *original* document's shape ids, which dangle against the
/// 7-slot synthesised header). The emitter clamps them to a safe
/// fallback at write time; in-range ids pass through untouched.
pub struct ShapeRefBounds {
    pub char_shapes: usize,
    pub para_shapes: usize,
    pub styles: usize,
    pub border_fills: usize,
    /// Numberings the header defines, counted from 1.
    pub numberings: usize,
}

impl ShapeRefBounds {
    /// No clamping — for callers (tests) that emit standalone
    /// sections without a header to validate against.
    pub fn unbounded() -> Self {
        Self {
            char_shapes: usize::MAX,
            para_shapes: usize::MAX,
            styles: usize::MAX,
            border_fills: usize::MAX,
            numberings: usize::MAX,
        }
    }

    /// Bounds for a real write: the DocInfo tables are what the
    /// header rewriter splices into the output header. An empty
    /// table means the header keeps its source entries untouched —
    /// unknown count, so don't clamp — except `border_fills`, which
    /// Markdown imports never populate: there the bundled skeleton's
    /// two entries are the only ones the output will have.
    pub fn from_doc(doc: &IrDocument) -> Self {
        let or_unbounded = |n: usize| if n == 0 { usize::MAX } else { n };
        Self {
            char_shapes: or_unbounded(doc.doc_info.char_shapes.len()),
            para_shapes: or_unbounded(doc.doc_info.para_shapes.len()),
            styles: or_unbounded(doc.doc_info.styles.len()),
            border_fills: if doc.doc_info.border_fills.is_empty() {
                super::skeleton::SKELETON_BORDER_FILL_COUNT
            } else {
                doc.doc_info.border_fills.len()
            },
            numberings: super::numbering::count(doc),
        }
    }

    /// The section's outline follows numbering `outlineShapeIDRef`, 0
    /// for none.
    fn clamp_outline(&self, sec_pr: &str) -> String {
        let mut xml = [sec_pr.to_string()];
        super::shape::set_attr(&mut xml, "hp:secPr", "outlineShapeIDRef", |v| {
            (v.parse::<usize>().ok()? > self.numberings).then(|| "0".into())
        });
        let [xml] = xml;
        xml
    }

    fn clamp_paragraph(&self, p: &mut Paragraph) {
        if (p.header.para_shape_id as usize) >= self.para_shapes {
            p.header.para_shape_id = 0;
        }
        if (p.header.style_id as usize) >= self.styles {
            p.header.style_id = 0;
        }
        for run in &mut p.char_shape_runs {
            if (run.char_shape_id as usize) >= self.char_shapes {
                run.char_shape_id = 0;
            }
        }
        for ctrl in &mut p.controls {
            match &mut ctrl.kind {
                ControlKind::Table(t) => self.clamp_table(t),
                other => other
                    .paragraph_lists_mut()
                    .into_iter()
                    .flatten()
                    .for_each(|p| self.clamp_paragraph(p)),
            }
        }
    }

    fn clamp_table(&self, t: &mut TableControl) {
        // Dangling table/cell fills fall back to the solid entry
        // (id 1 in the skeleton) so tables keep visible grid lines —
        // clamping to the borderless 0 would erase every table edge.
        let fallback: u16 = if self.border_fills >= 2 { 1 } else { 0 };
        if (t.border_fill_id as usize) >= self.border_fills {
            t.border_fill_id = fallback;
        }
        for z in &mut t.valid_zones {
            if (z.border_fill_id as usize) >= self.border_fills {
                z.border_fill_id = fallback;
            }
        }
        for c in &mut t.cells {
            if (c.border_fill_id as usize) >= self.border_fills {
                c.border_fill_id = fallback;
            }
            for p in &mut c.paragraphs {
                self.clamp_paragraph(p);
            }
        }
    }
}

pub fn write_section_xml(
    section: &Section,
    bin_data: &[BinaryEntry],
    bounds: &ShapeRefBounds,
) -> Result<Vec<u8>, IrError> {
    // Clamp dangling shape refs on a working copy so the caller's IR
    // stays untouched (re-exports must keep the original ids).
    let mut paragraphs = section.paragraphs.clone();
    for p in &mut paragraphs {
        bounds.clamp_paragraph(p);
    }
    let section = &Section {
        properties: section.properties.clone(),
        paragraphs,
        raw_records: section.raw_records.clone(),
        stream_bytes: None,
        sec_pr_xml: section.sec_pr_xml.clone(),
    };
    let bin_lookup: BinLookup = bin_data
        .iter()
        .filter_map(|e| {
            let stem = e.id.split_once('.').map(|(s, _)| s).unwrap_or(&e.id).to_string();
            entry_bin_id(e).map(|id| (id, stem))
        })
        .collect();

    let mut out = String::new();
    out.push_str(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?>"#);
    out.push_str(&format!("<hs:sec {NS_DECL}>"));

    // Synthetic leading `<hp:p>` carrying `<hp:secPr>` (page size /
    // margins / direction). Real HWPX folds secPr into the first
    // content paragraph's first run; viewers — Hancom HWP 2014
    // included — refuse to render anything when secPr is absent
    // because they have no page geometry to lay text into.
    // Emitting it as a dedicated zero-text paragraph keeps the
    // typed emitter simple and matches what Hancom-authored docs
    // produce when the document opens to a blank state.
    //
    // When the source captured its original prolog (`<hp:secPr>` +
    // the `<hp:ctrl><hp:colPr/>` column definition) verbatim, fold
    // it into the FIRST CONTENT paragraph's leading run — exactly
    // where Hancom puts it. Margins / gutter / column definition
    // decide the body width, and a different body width re-wraps
    // every line on re-layout; a separate zero-text carrier
    // paragraph would also add a phantom blank line at the top.
    let synthesised = match section.sec_pr_xml {
        Some(_) => None,
        None => sec_pr_from_hwp5_records(section),
    };
    let prolog = section.sec_pr_xml.as_deref().or(synthesised.as_deref());
    let prolog = prolog.map(|xml| bounds.clamp_outline(xml));
    let prolog = prolog.as_deref();
    if prolog.is_none() || section.paragraphs.is_empty() {
        // No captured prolog (HWP5 / from-scratch), or nothing to
        // fold it into — fall back to the synthetic A4 carrier.
        match prolog {
            Some(sec_pr) => {
                out.push_str(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0">"#);
                out.push_str(sec_pr);
                out.push_str(r#"</hp:run></hp:p>"#);
            }
            None => out.push_str(SEC_PR_PARAGRAPH),
        }
    }
    let fold_into_first = prolog.is_some() && !section.paragraphs.is_empty();

    for (i, para) in section.paragraphs.iter().enumerate() {
        // Offset paragraph ids by 1 so the synthetic leading
        // paragraph keeps id=0 to itself.
        let mut lead = String::new();
        if fold_into_first && i == 0 {
            lead.push_str(prolog.unwrap_or_default());
        }
        for columns in super::columns::own_definitions(section, i) {
            lead.push_str(&super::columns::to_xml(columns));
        }
        let lead = (!lead.is_empty()).then_some(lead.as_str());
        emit_paragraph(para, &mut out, (i as u32) + 1, &bin_lookup, lead);
    }

    out.push_str("</hs:sec>");
    let known = |id: &str| bin_lookup.values().any(|stem| stem == id);
    Ok(super::blank::blank_missing_images(&out, &known).into_owned().into_bytes())
}

/// Build the section prolog (`<hp:secPr>` + column definition) for a
/// HWP5-sourced section from its `PAGE_DEF` / `PAGE_BORDER_FILL`
/// records, so the paper size and margins survive into HWPX. Without
/// it the generic A4 carrier below decides the body width, and any
/// table laid out for the real width overflows the page. `None` when
/// the section carries no `PAGE_DEF` (from-scratch documents).
pub(crate) fn sec_pr_from_hwp5_records(section: &Section) -> Option<String> {
    const PAGE_DEF: u16 = 0x0049;
    const FOOTNOTE_SHAPE: u16 = 0x004A;
    const PAGE_BORDER_FILL: u16 = 0x004B;
    let records = || {
        section
            .raw_records
            .iter()
            .chain(section.paragraphs.first().into_iter().flat_map(|p| p.raw_records.iter()))
    };
    let def = records().find(|r| r.tag == PAGE_DEF && r.data.len() >= 40)?;
    let u = |i: usize| u32::from_le_bytes(def.data[i..i + 4].try_into().unwrap());
    let attr = u(36);
    let landscape = if attr & 1 != 0 { "NARROWLY" } else { "WIDELY" };
    let gutter_type = match (attr >> 1) & 3 {
        1 => "LEFT_RIGHT",
        2 => "TOP_BOTTOM",
        _ => "LEFT_ONLY",
    };

    // `secd`: u32 property, u16 column gap, u16 line and character
    // grid, u32 default tab, u16 outline numbering, first page,
    // picture, table and equation number.
    let secd = section
        .paragraphs
        .first()
        .and_then(|p| {
            p.controls.iter().find_map(|c| match &c.kind {
                ControlKind::Unknown { code, data } if code == b"dces" => Some(data.as_slice()),
                _ => None,
            })
        })
        .filter(|d| d.len() >= 24);
    let sh = |i: usize, default: u16| {
        secd.map_or(default, |d| u16::from_le_bytes([d[i], d[i + 1]]))
    };
    let prop = u32::from(sh(0, 0)) | u32::from(sh(2, 0)) << 16;
    let tab = u32::from(sh(10, 8000)) | u32::from(sh(12, 0)) << 16;
    let hide = |bit: u32| prop >> bit & 1;

    let mut out = String::new();
    out.push_str(&format!(
        concat!(
            r#"<hp:secPr id="" textDirection="HORIZONTAL" spaceColumns="{gap}" tabStop="{tab}" tabStopVal="{half}" tabStopUnit="HWPUNIT" outlineShapeIDRef="{outline}" memoShapeIDRef="0" textVerticalWidthHead="0" masterPageCnt="0">"#,
            r#"<hp:grid lineGrid="{lines}" charGrid="{chars}" wonggojiFormat="0"/>"#,
            r#"<hp:startNum pageStartsOn="{starts}" page="{page}" pic="{pic}" tbl="{tbl}" equation="{eq}"/>"#,
            r#"<hp:visibility hideFirstHeader="{h0}" hideFirstFooter="{h1}" hideFirstMasterPage="{h2}" border="{border}" fill="{fill}" hideFirstPageNum="{h5}" hideFirstEmptyLine="{h19}" showLineNumber="0"/>"#,
            r#"<hp:lineNumberShape restartType="0" countBy="0" distance="0" startNumber="0"/>"#,
        ),
        gap = sh(4, 1134),
        tab = tab,
        half = tab / 2,
        outline = sh(14, 0),
        lines = sh(6, 0),
        chars = sh(8, 0),
        starts = ["BOTH", "EVEN", "ODD", "BOTH"][(prop >> 20 & 3) as usize],
        page = sh(16, 0), pic = sh(18, 0), tbl = sh(20, 0), eq = sh(22, 0),
        h0 = hide(0), h1 = hide(1), h2 = hide(2), h5 = hide(5), h19 = hide(19),
        border = match (hide(3), hide(8)) { (1, _) => "HIDE_FIRST", (_, 1) => "SHOW_FIRST", _ => "SHOW_ALL" },
        fill = match (hide(4), hide(9)) { (1, _) => "HIDE_FIRST", (_, 1) => "SHOW_FIRST", _ => "SHOW_ALL" },
    ));
    out.push_str(&format!(
        r#"<hp:pagePr landscape="{landscape}" width="{w}" height="{h}" gutterType="{gutter_type}"><hp:margin header="{hd}" footer="{ft}" gutter="{g}" left="{l}" right="{r}" top="{t}" bottom="{b}"/></hp:pagePr>"#,
        w = u(0), h = u(4), l = u(8), r = u(12), t = u(16), b = u(20),
        hd = u(24), ft = u(28), g = u(32),
    ));
    let mut shapes = records().filter(|r| r.tag == FOOTNOTE_SHAPE && r.data.len() >= 28);
    let default_foot = r##"<hp:footNotePr><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="850" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="EACH_COLUMN" beneathText="0"/></hp:footNotePr>"##;
    let default_end = r##"<hp:endNotePr><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="0" belowLine="0" aboveLine="0"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="END_OF_DOCUMENT" beneathText="0"/></hp:endNotePr>"##;
    let foot = shapes.next().map(|r| note_shape(&r.data, "footNotePr"));
    let end = shapes.next().map(|r| note_shape(&r.data, "endNotePr"));
    out.push_str(foot.as_deref().unwrap_or(default_foot));
    out.push_str(end.as_deref().unwrap_or(default_end));
    // PAGE_BORDER_FILL: u32 attr, 4 × u16 offsets (L R T B), u16 fill id;
    // one record each for both / even / odd pages, in that order.
    let borders: Vec<_> = records()
        .filter(|r| r.tag == PAGE_BORDER_FILL && r.data.len() >= 14)
        .collect();
    for (kind, rec) in ["BOTH", "EVEN", "ODD"].iter().zip(borders) {
        let a = u32::from_le_bytes(rec.data[0..4].try_into().unwrap());
        let h = |i: usize| u16::from_le_bytes(rec.data[i..i + 2].try_into().unwrap());
        if h(12) == 0 {
            continue; // id 0 = no fill; a dangling ref breaks strict viewers
        }
        out.push_str(&format!(
            r#"<hp:pageBorderFill type="{kind}" borderFillIDRef="{id}" textBorder="{tb}" headerInside="{hi}" footerInside="{fi}" fillArea="{fa}"><hp:offset left="{l}" right="{r}" top="{t}" bottom="{b}"/></hp:pageBorderFill>"#,
            id = h(12),
            tb = if a & 1 != 0 { "PAPER" } else { "CONTENT" },
            hi = (a >> 1) & 1,
            fi = (a >> 2) & 1,
            fa = match (a >> 3) & 3 { 1 => "PAGE", 2 => "BORDER", _ => "PAPER" },
            l = h(4), r = h(6), t = h(8), b = h(10),
        ));
    }
    out.push_str("</hp:secPr>");
    let columns = section.paragraphs.first().and_then(|p| {
        p.controls.iter().find_map(super::columns::definition)
    });
    match columns {
        Some(data) => out.push_str(&super::columns::to_xml(data)),
        None => out.push_str(super::columns::SINGLE),
    }
    Some(out)
}

/// FOOTNOTE_SHAPE: u32 property, user, prefix and suffix character,
/// u16 first number, i32 line length, u16 space above and below the
/// line and between notes, u8 line type, u8 line width, u32 colour.
fn note_shape(d: &[u8], tag: &str) -> String {
    let h = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
    let char = |i: usize| {
        let c = char::from_u32(u32::from(h(i))).filter(|c| *c >= ' ');
        c.map(|c| escape_xml(&c.to_string())).unwrap_or_default()
    };
    let p = u32::from(h(0)) | u32::from(h(2)) << 16;
    let foot = tag == "footNotePr";
    let place = match (foot, p >> 8 & 3) {
        (true, 1) => "MERGED_COLUMN",
        (true, 2) => "RIGHT_MOST_COLUMN",
        (true, _) => "EACH_COLUMN",
        (false, 1) => "END_OF_SECTION",
        (false, _) => "END_OF_DOCUMENT",
    };
    format!(
        concat!(
            r#"<hp:{tag}><hp:autoNumFormat type="{format}" userChar="{user}" prefixChar="{prefix}" suffixChar="{suffix}" supscript="{sup}"/>"#,
            r##"<hp:noteLine length="{length}" type="{line}" width="{width} mm" color="#{r:02X}{g:02X}{b:02X}"/>"##,
            r#"<hp:noteSpacing betweenNotes="{between}" belowLine="{below}" aboveLine="{above}"/>"#,
            r#"<hp:numbering type="{numbering}" newNum="{first}"/>"#,
            r#"<hp:placement place="{place}" beneathText="{beneath}"/></hp:{tag}>"#,
        ),
        tag = tag,
        format = super::shape::number_format(p),
        user = char(4), prefix = char(6), suffix = char(8),
        sup = p >> 12 & 1,
        length = i32::from_le_bytes([d[12], d[13], d[14], d[15]]),
        line = super::columns::line_type(d[22]),
        width = super::columns::line_width(d[23]),
        r = d[24], g = d[25], b = d[26],
        between = h(20), below = h(18), above = h(16),
        numbering = match p >> 10 & 3 { 1 => "ON_SECTION", 2 if foot => "ON_PAGE", _ => "CONTINUOUS" },
        first = h(10).max(1),
        place = place,
        beneath = p >> 13 & 1,
    )
}

/// Default A4-portrait section properties paragraph. Page size and
/// margins mirror Hancom-authored doc fixtures (A4 = 59528 × 84188
/// HWPUNIT, ~25mm side margins). Wrapped in a zero-text `<hp:p>` /
/// `<hp:run>` so it's a valid HWPX prolog without disturbing the
/// content paragraphs that follow.
const SEC_PR_PARAGRAPH: &str = concat!(
    r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">"#,
    r#"<hp:run charPrIDRef="0">"#,
    r#"<hp:secPr id="" textDirection="HORIZONTAL" spaceColumns="1134" tabStop="8000" tabStopVal="4000" tabStopUnit="HWPUNIT" outlineShapeIDRef="0" memoShapeIDRef="0" textVerticalWidthHead="0" masterPageCnt="0">"#,
    r#"<hp:grid lineGrid="0" charGrid="0" wonggojiFormat="0"/>"#,
    r#"<hp:startNum pageStartsOn="BOTH" page="0" pic="0" tbl="0" equation="0"/>"#,
    r#"<hp:visibility hideFirstHeader="0" hideFirstFooter="0" hideFirstMasterPage="0" border="SHOW_ALL" fill="SHOW_ALL" hideFirstPageNum="0" hideFirstEmptyLine="0" showLineNumber="0"/>"#,
    r#"<hp:lineNumberShape restartType="0" countBy="0" distance="0" startNumber="0"/>"#,
    r#"<hp:pagePr landscape="WIDELY" width="59528" height="84188" gutterType="LEFT_ONLY">"#,
    r#"<hp:margin header="850" footer="850" gutter="0" left="3000" right="3000" top="1417" bottom="1417"/>"#,
    r#"</hp:pagePr>"#,
    r##"<hp:footNotePr><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="850" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="EACH_COLUMN" beneathText="0"/></hp:footNotePr>"##,
    r##"<hp:endNotePr><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="0" belowLine="0" aboveLine="0"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="END_OF_DOCUMENT" beneathText="0"/></hp:endNotePr>"##,
    r#"<hp:pageBorderFill type="BOTH" borderFillIDRef="0" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER"/>"#,
    r#"<hp:pageBorderFill type="EVEN" borderFillIDRef="0" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER"/>"#,
    r#"<hp:pageBorderFill type="ODD" borderFillIDRef="0" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER"/>"#,
    r#"</hp:secPr>"#,
    r#"</hp:run>"#,
    r#"<hp:linesegarray><hp:lineseg textpos="0" vertpos="0" vertsize="1000" textheight="1000" baseline="850" spacing="600" horzpos="0" horzsize="42520" flags="393216"/></hp:linesegarray>"#,
    r#"</hp:p>"#,
);

/// Same parser as `asset_pipeline::bin_id_from_entry_id` and the
/// writer's `entry_bin_id`. Kept local to avoid a cross-module
/// dep here; the lookup needs the same numeric `bin_id` HWP5 /
/// HWPX readers store on `PictureControl::bin_id`.
pub(crate) fn entry_bin_id(entry: &BinaryEntry) -> Option<u16> {
    let stem = entry
        .id
        .split_once('.')
        .map(|(s, _)| s)
        .unwrap_or(&entry.id);
    if let Some(rest) = stem.strip_prefix("BIN") {
        return u16::from_str_radix(rest, 16).ok();
    }
    let digits: String = stem
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u16>().ok()
}

/// Render `<hp:linesegarray>` from the paragraph's captured line
/// segments (`PARA_LINE_SEG` ↔ `<hp:lineseg>` is a 1:1 field map).
/// Emits every segment so multi-line paragraphs report their true
/// height. When none were captured the element is omitted entirely:
/// Hancom re-runs line layout for paragraphs without a linesegarray,
/// whereas a synthesised placeholder (vertpos=0) is trusted verbatim
/// and stacks every paragraph at the same position — verified on a
/// real 37-page document, 2026-07-02. `vertpos` is cumulative within
/// its list (body flow / cell), so a stale-but-plausible guess is
/// strictly worse than absence.
///
/// Never one whose lines start past the text, though: Hangul 2014 stops
/// reading the document right there and shows what it has so far, with
/// default margins. That happens when something the source counted (a
/// control takes 8 units) didn't make it into the paragraph.
fn render_linesegarray(para: &Paragraph, lead: Option<&str>, out: &mut String) {
    let Some(last) = para.line_segments.iter().map(|s| s.text_start).max() else { return };
    if last > 0 && last > written_units(para, lead) {
        return;
    }
    out.push_str("<hp:linesegarray>");
    {
        for s in &para.line_segments {
            out.push_str(&format!(
                r#"<hp:lineseg textpos="{tp}" vertpos="{vp}" vertsize="{vs}" textheight="{th}" baseline="{bl}" spacing="{sp}" horzpos="{hp}" horzsize="{hs}" flags="{fl}"/>"#,
                tp = s.text_start,
                vp = s.vertical_position_hwpu,
                vs = s.line_height_hwpu,
                th = s.text_height_hwpu,
                bl = s.baseline_distance_hwpu,
                sp = s.line_spacing_hwpu,
                hp = s.start_x_hwpu,
                hs = s.width_hwpu,
                fl = s.tag,
            ));
        }
    }
    out.push_str("</hp:linesegarray>");
}

/// Length of the paragraph as `textpos` counts it: 8 for a control,
/// object or tab, 1 for any other UTF-16 unit.
fn written_units(para: &Paragraph, lead: Option<&str>) -> u32 {
    let lead = lead.map_or(0, |l| l.matches("<hp:secPr ").count() + l.matches("<hp:colPr ").count());
    let text: usize = para
        .text
        .chars()
        .map(|c| match c {
            '\u{FFFC}' => 0,
            '\t' => 8,
            c => c.len_utf16(),
        })
        .sum();
    let elements = inline_content(para)
        .iter()
        .filter(|(item, ..)| !matches!(item, Inline::Xml(xml) if stands_in_text(xml)))
        .count();
    (8 * (lead + elements) + text) as u32
}

/// A paragraph list as it stands in a `<hp:subList>`.
pub(crate) fn list_xml(paragraphs: &[Paragraph]) -> String {
    let mut out = String::new();
    for (i, p) in paragraphs.iter().enumerate() {
        emit_paragraph(p, &mut out, i as u32, &BinLookup::new(), None);
    }
    out
}

fn emit_paragraph(
    para: &Paragraph,
    out: &mut String,
    id: u32,
    bin_lookup: &BinLookup,
    lead: Option<&str>,
) {
    let para_pr = para.header.para_shape_id;
    let style = para.header.style_id;
    let page_break = para.header.page_break_before as u8;
    let column_break = para.header.column_break_before() as u8;
    out.push_str(&format!(
        r#"<hp:p id="{id}" paraPrIDRef="{para_pr}" styleIDRef="{style}" pageBreak="{page_break}" columnBreak="{column_break}" merged="0">"#
    ));
    // Section prolog (`<hp:secPr>` + colPr ctrl) rides in its own
    // leading run of the first content paragraph — Hancom's layout.
    // So does a column definition that takes over mid-section.
    if let Some(lead) = lead {
        // The run takes the paragraph's own character shape: on an
        // otherwise empty first line it is what sets the line height,
        // and slot 0 is usually a larger body font.
        let cs = para.char_shape_runs.first().map_or(0, |r| r.char_shape_id);
        out.push_str(&format!(r#"<hp:run charPrIDRef="{cs}">"#));
        out.push_str(lead);
        out.push_str("</hp:run>");
    }

    // HWPX paragraph bodies are structured as a sequence of `<hp:run>`s.
    // If the paragraph has char_shape_runs, split at each boundary so
    // each run carries the right charPrIDRef.
    if para.char_shape_runs.is_empty() {
        // No style info captured — emit one run with default style
        // and hang every control off it so nested tables survive.
        let text: Vec<u16> = para.text.encode_utf16().collect();
        let range = (0, text.len() as u32, text.as_slice());
        emit_run_with_range(out, 0, range, &inline_content(para), bin_lookup);
    } else {
        emit_paragraph_as_split_runs(para, out, bin_lookup);
    }

    // `<hp:linesegarray>` — one `<hp:lineseg>` per visual line. When
    // the paragraph carries its real line layout (preserved from the
    // source `PARA_LINE_SEG` record), emit every segment so multi-line
    // paragraphs advance the correct vertical distance. A paragraph
    // that wrapped to N lines but emits a single seed lineseg makes
    // cache-trusting viewers stack all N lines (and the next paragraph)
    // at the same Y — the overlap bug. Falls back to a single Hancom
    // 10pt-on-A4 default only when no layout was captured.
    render_linesegarray(para, lead, out);

    out.push_str("</hp:p>");
}

/// Something that stands between the characters of a paragraph.
#[derive(Clone, Copy)]
enum Inline<'a> {
    Object(&'a ControlKind),
    Xml(&'a str),
}

/// A tab as written when nothing says how far it reaches.
pub(crate) const PLAIN_TAB: &str = r#"<hp:tab width="4000" leader="0" type="1"/>"#;

/// Whether this element goes inside `<hp:t>`, next to the characters.
/// None of these counts as one.
pub(crate) fn stands_in_text(xml: &str) -> bool {
    ["tab", "markpenBegin", "markpenEnd", "titleMark", "insertBegin", "insertEnd", "deleteBegin", "deleteEnd"]
        .iter()
        .any(|name| {
            xml.strip_prefix("<hp:")
                .and_then(|x| x.strip_prefix(name))
                .is_some_and(|x| x.starts_with([' ', '/']))
        })
}

/// What stands in the paragraph's text, where (UTF-16 offset) and in
/// which character shape if that is known, in text order. XML kept at an object's offset goes before the object:
/// what follows it is one further, past its mark.
fn inline_content(para: &Paragraph) -> Vec<(Inline<'_>, u32, Option<u32>)> {
    let mut all: Vec<_> = para
        .inline_xml
        .iter()
        .map(|x| (Inline::Xml(x.xml.as_str()), x.at, x.char_shape))
        .collect();
    all.extend(
        crate::inline_objects::offsets(para)
            .into_iter()
            .map(|(i, at)| (Inline::Object(&para.controls[i].kind), at, None)),
    );
    all.sort_by_key(|(_, at, _)| *at);
    all
}

/// Walk the paragraph's char_shape_runs, emitting one `<hp:run>` per
/// contiguous stretch, each with the objects whose mark falls in it.
fn emit_paragraph_as_split_runs(para: &Paragraph, out: &mut String, bin_lookup: &BinLookup) {
    let text_u16: Vec<u16> = para.text.encode_utf16().collect();
    let total = text_u16.len() as u32;
    // HWP5 run boundaries count raw PARA_TEXT units (a tab or object
    // anchor is 8), not units of the decoded text. Translate them, or
    // every style change after a tab lands 7 characters late.
    const PARA_TEXT: u16 = 0x0043;
    let offsets = para
        .raw_records
        .iter()
        .find(|r| r.tag == PARA_TEXT)
        .map(crate::hwp::streams::paragraph_text::raw_to_text_offsets);
    let at = |raw: u32| match &offsets {
        Some(map) => map.get(raw as usize).copied().unwrap_or(total),
        None => raw,
    };
    let inline = inline_content(para);
    let mut placed = 0;
    for (i, run) in para.char_shape_runs.iter().enumerate() {
        let end = para
            .char_shape_runs
            .get(i + 1)
            .map(|r| at(r.start))
            .unwrap_or(total);
        // An element whose shape no run has here, since the text before it
        // was given another, gets a run of its own.
        let start = at(run.start);
        let here = para.char_shape_runs[i..].iter().take_while(|r| at(r.start) == start);
        let shapes: Vec<u32> = here.map(|r| r.char_shape_id).collect();
        while let Some((Inline::Xml(xml), o, Some(shape))) = inline.get(placed) {
            if (*o).min(total) != start || shapes.contains(shape) || stands_in_text(xml) {
                break;
            }
            let own = &inline[placed..placed + 1];
            emit_run_with_range(out, *shape, (start, start, &text_u16), own, bin_lookup);
            placed += 1;
        }
        let is_last = i + 1 == para.char_shape_runs.len();
        // Objects anchored in this run; the last one takes what's left.
        // Where runs meet, an element goes to the one of its shape.
        let upto = if is_last {
            inline.len()
        } else {
            placed + inline[placed..]
                .iter()
                .take_while(|(_, o, shape)| {
                    *o < end || (*o).min(total) == end && *shape == Some(run.char_shape_id)
                })
                .count()
        };
        emit_run_with_range(
            out,
            run.char_shape_id,
            (start, end, &text_u16),
            &inline[placed..upto],
            bin_lookup,
        );
        placed = upto;
    }
}

/// Emit a single `<hp:run>` over `range`, the `(start, end,
/// full_utf16)` slice of the paragraph it covers. `inline` lists what
/// is anchored in this run, written between the text around it.
fn emit_run_with_range(
    out: &mut String,
    char_shape_id: u32,
    range: (u32, u32, &[u16]),
    inline: &[(Inline<'_>, u32, Option<u32>)],
    bin_lookup: &BinLookup,
) {
    out.push_str(&format!(r#"<hp:run charPrIDRef="{char_shape_id}">"#));

    let (start, end, full_utf16) = range;
    let slice = |from: u32, to: u32| {
        let s = from as usize;
        let e = (to as usize).min(full_utf16.len());
        if s < e { String::from_utf16_lossy(&full_utf16[s..e]) } else { String::new() }
    };

    // The IR's text carries U+FFFC as a placeholder for its objects.
    // It must not reach the output: Hancom viewers would draw the
    // literal "obj" glyph.
    let emit_text = |text: String, out: &mut String| {
        let visible_text: String = text.chars().filter(|c| *c != '\u{FFFC}').collect();
        if !visible_text.is_empty() {
            emit_text_with_linebreaks(&visible_text, out);
        }
    };
    let mut from = start;
    for (item, at, _) in inline {
        // Past the end means at the end.
        let at = (*at).min(end.max(start));
        emit_text(slice(from, at), out);
        from = from.max(at);
        match item {
            Inline::Object(ControlKind::Table(t)) => emit_table(t, out, bin_lookup),
            Inline::Object(ControlKind::Equation(eq)) => super::shape::emit_equation(eq, out),
            Inline::Object(ControlKind::TextBox(b)) => emit_text_box(b, out, bin_lookup),
            Inline::Object(ControlKind::Picture(p)) => emit_picture(p, out, bin_lookup),
            // Shapes HWP5 has and the IR doesn't type: a known gap.
            Inline::Object(ControlKind::Unknown { .. }) => {}
            // The tab it describes; gone if the text was edited.
            Inline::Xml(xml) if xml.starts_with("<hp:tab ") => {
                if from < end && full_utf16.get(from as usize) == Some(&(b'\t' as u16)) {
                    push_text(xml, out);
                    from += 1;
                }
            }
            Inline::Xml(xml) if stands_in_text(xml) => push_text(xml, out),
            Inline::Xml(xml) => push_with_images(xml, bin_lookup, out),
        }
    }
    emit_text(slice(from, end), out);

    out.push_str("</hp:run>");
}

/// XML made from HWP5 records (a header with a logo in it) names images
/// `image1`; the manifest may call them something else.
fn push_with_images(xml: &str, bin_lookup: &BinLookup, out: &mut String) {
    const REF: &str = "binaryItemIDRef=\"";
    let mut rest = xml;
    while let Some(i) = rest.find(REF) {
        let (before, after) = rest.split_at(i + REF.len());
        out.push_str(before);
        let id = after.split('"').next().unwrap_or("");
        let known = id
            .strip_prefix("image")
            .and_then(|n| bin_lookup.get(&n.parse().ok()?));
        out.push_str(known.map_or(id, |name| name));
        rest = &after[id.len()..];
    }
    out.push_str(rest);
}

/// Split on `\n` boundaries, emitting `<hp:lineBreak/>` between
/// segments. Matches HWPX convention where in-paragraph line breaks
/// are their own self-closing element rather than embedded whitespace.
///
/// Both `<hp:lineBreak/>` and `<hp:tab/>` go INSIDE the `<hp:t>`, the
/// way Hancom writes them. As siblings between two `<hp:t>` elements
/// Hancom drops them, and a literal tab character in the text is not
/// a tab stop either.
fn emit_text_with_linebreaks(text: &str, out: &mut String) {
    let mut xml = String::with_capacity(text.len());
    // U+00A0 / U+2003 are how the HWP5 reader spells the non-breaking
    // and fixed-width blanks (0x1E / 0x1F). Hancom writes them as
    // elements; as plain characters they stretch with justification
    // like any other space and the lines break elsewhere.
    let mut rest = text;
    while let Some((i, c)) = rest
        .char_indices()
        .find(|(_, c)| matches!(c, '\n' | '\t' | '\u{00A0}' | '\u{2003}'))
    {
        xml.push_str(&escape_xml(&rest[..i]));
        xml.push_str(match c {
            '\n' => "<hp:lineBreak/>",
            '\u{00A0}' => "<hp:nbSpace/>",
            '\u{2003}' => "<hp:fwSpace/>",
            _ => PLAIN_TAB,
        });
        rest = &rest[i + c.len_utf8()..];
    }
    xml.push_str(&escape_xml(rest));
    push_text(&xml, out);
}

/// Add to the run's text, in the `<hp:t>` before if that is the last
/// thing in the run.
fn push_text(xml: &str, out: &mut String) {
    const CLOSE: &str = "</hp:t>";
    if out.ends_with(CLOSE) {
        out.truncate(out.len() - CLOSE.len());
    } else {
        out.push_str("<hp:t>");
    }
    out.push_str(xml);
    out.push_str(CLOSE);
}

fn emit_table(t: &TableControl, out: &mut String, bin_lookup: &BinLookup) {
    // Placement comes from the source's object header when there is
    // one. The fallbacks describe a plain inline table and are only
    // right for tables built from scratch: applied to a real document
    // they add an outer margin the author never set and pin floating
    // tables into the text line, which shifts everything below.
    let l = t.layout;
    let a = l.map_or(0, |l| l.attribute);
    let pick = |shift: u32, mask: u32, names: &[&'static str], default: &'static str| {
        l.and_then(|_| names.get(((a >> shift) & mask) as usize).copied())
            .unwrap_or(default)
    };
    out.push_str(&format!(
        concat!(
            r#"<hp:tbl id="0" zOrder="{z}" numberingType="TABLE" "#,
            r#"textWrap="{wrap}" textFlow="{flow}" lock="{lock}" "#,
            r#"dropcapstyle="None" pageBreak="{brk}" repeatHeader="{rep}" "#,
            r#"rowCnt="{rows}" colCnt="{cols}" cellSpacing="{spacing}" "#,
            r#"borderFillIDRef="{border}" noAdjust="{fixed}">"#,
        ),
        fixed = t.no_adjust as u8,
        lock = t.locked as u8,
        z = l.map_or(0, |l| l.z_order),
        wrap = pick(21, 7, &["SQUARE", "TOP_AND_BOTTOM", "BEHIND_TEXT", "IN_FRONT_OF_TEXT"], "TOP_AND_BOTTOM"),
        flow = pick(24, 3, &["BOTH_SIDES", "LEFT_ONLY", "RIGHT_ONLY", "LARGEST_ONLY"], "BOTH_SIDES"),
        // TABLE attribute bits 0-1: split at page boundary; bit 2:
        // repeat the header row. From-scratch tables (attribute 0,
        // no layout) keep the permissive defaults. HWP5's 2 is
        // HWPX "CELL" — checked in Hangul 2014: written as "TABLE",
        // a row that fits at the page bottom moves to the next page.
        brk = match (l.is_some(), t.attribute & 3) {
            (false, _) | (true, 2) => "CELL",
            (true, 1) => "TABLE",
            (true, _) => "NONE",
        },
        rep = if l.is_some() { (t.attribute >> 2) & 1 } else { 1 },
        rows = t.rows,
        cols = t.cols,
        spacing = t.cell_spacing,
        border = t.border_fill_id,
    ));

    // `<hp:sz>` / `<hp:pos>` / `<hp:outMargin>` / `<hp:inMargin>` —
    // every Hancom-authored `<hp:tbl>` carries these four layout
    // children right after the opening tag. Without them viewers
    // can't determine the table's bounding box or anchor and fall
    // back to broken zero-size rendering. Without a source size,
    // compute the extent from cell widths/heights; clamp to 1 HWPU
    // so a degenerate empty table still emits valid attributes.
    let table_w: u32 = t
        .cells
        .iter()
        .filter(|c| c.row == 0)
        .map(|c| c.width_hwpu)
        .sum::<u32>()
        .max(1);
    let table_h: u32 = (0..t.rows)
        .map(|r| {
            t.cells
                .iter()
                .filter(|c| c.row == r)
                .map(|c| c.height_hwpu)
                .max()
                .unwrap_or(0)
        })
        .sum::<u32>()
        .max(1);
    // Source inner padding when there is a source, 0 included; the
    // Hancom default only for from-scratch tables. A different padding
    // changes each cell's text width → re-wrap.
    let im = if l.is_none() && t.padding == [0; 4] { [141; 4] } else { t.padding };
    let om = l.map_or([283; 4], |l| super::shape::out_margin(&l));
    out.push_str(&format!(
        concat!(
            r#"<hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/>"#,
            r#"<hp:pos treatAsChar="{tac}" affectLSpacing="{als}" flowWithText="{fwt}" "#,
            r#"allowOverlap="{ovl}" holdAnchorAndSO="0" vertRelTo="{vrel}" horzRelTo="{hrel}" "#,
            r#"vertAlign="{valign}" horzAlign="{halign}" vertOffset="{voff}" horzOffset="{hoff}"/>"#,
            r#"<hp:outMargin left="{ol}" right="{or}" top="{ot}" bottom="{ob}"/>"#,
            r#"{before}<hp:inMargin left="{il}" right="{ir}" top="{it}" bottom="{ib}"/>{after}"#,
        ),
        before = t.extra_xml[0],
        after = t.extra_xml[1],
        w = l.map_or(table_w, |l| l.width.max(1)),
        h = l.map_or(table_h, |l| l.height.max(1)),
        tac = if l.is_some() { a & 1 } else { 1 },
        als = (a >> 2) & 1,
        fwt = if l.is_some() { (a >> 13) & 1 } else { 1 },
        ovl = (a >> 14) & 1,
        vrel = pick(3, 3, &["PAPER", "PAGE", "PARA"], "PARA"),
        hrel = pick(8, 3, &["PAPER", "PAGE", "COLUMN", "PARA"], "PARA"),
        valign = pick(5, 7, &["TOP", "CENTER", "BOTTOM", "INSIDE", "OUTSIDE"], "TOP"),
        halign = pick(10, 7, &["LEFT", "CENTER", "RIGHT", "INSIDE", "OUTSIDE"], "LEFT"),
        // Hancom writes a negative offset as the unsigned 32-bit number;
        // Hangul takes "-300" for 0.
        voff = l.map_or(0, |l| l.vert_offset as u32),
        hoff = l.map_or(0, |l| l.horz_offset as u32),
        ol = om[0], or = om[1], ot = om[2], ob = om[3],
        il = im[0], ir = im[1], it = im[2], ib = im[3],
    ));

    // Group cells by row-index into `<hp:tr>` wrappers so the output
    // is predictable for viewers that require the wrapper. Cells
    // without a direct row match still live inside one of the row
    // groups — IR cells always carry an explicit `row`/`col`.
    for r in 0..t.rows {
        let mut row_cells: Vec<&TableCell> =
            t.cells.iter().filter(|c| c.row == r).collect();
        row_cells.sort_by_key(|c| c.col);
        if row_cells.is_empty() {
            continue;
        }
        out.push_str("<hp:tr>");
        for cell in row_cells {
            emit_cell(cell, out, bin_lookup, t.layout.is_some());
        }
        out.push_str("</hp:tr>");
    }

    out.push_str(&t.extra_xml[2]);
    out.push_str("</hp:tbl>");
}

fn emit_cell(cell: &TableCell, out: &mut String, bin_lookup: &BinLookup, hwp5_source: bool) {
    out.push_str(&format!(
        concat!(
            r#"<hp:tc name="{name}" header="{header}" hasMargin="{margin}" protect="0" "#,
            r#"editable="0" dirty="0" borderFillIDRef="{border}">"#,
        ),
        // `property` is the HWP5 list-header attribute: bits 5-6
        // vertical alignment, bit 16 "cell has its own inner margin".
        // Without that flag Hangul applies the table's margin, which
        // widens a column narrower than that margin allows. Tables
        // built from scratch leave it 0 and get the defaults.
        // Bit 18 marks a title cell — the row a table with
        // `repeatHeader` reprints at the top of each page it spans.
        header = if hwp5_source { (cell.property >> 18) & 1 } else { 0 },
        margin = if hwp5_source { (cell.property >> 16) & 1 } else { 0 },
        name = escape_xml(cell.name.as_deref().unwrap_or_default()),
        border = cell.border_fill_id,
    ));
    let vert_align = match (hwp5_source, (cell.property >> 5) & 3) {
        (true, 0) => "TOP",
        (true, 2) => "BOTTOM",
        _ => "CENTER",
    };

    // Cell paragraphs live inside `<hp:subList>`. Reuse the top-
    // level paragraph emitter so cell bodies share the exact same
    // rules (runs, linebreaks, nested tables).
    // List-header bits 3-4: how an over-long line is handled —
    // wrap, squeeze the letter spacing to stay on one line, or keep.
    let line_wrap = match (hwp5_source, (cell.property >> 3) & 3) {
        (true, 1) => "SQUEEZE",
        (true, 2) => "KEEP",
        _ => "BREAK",
    };
    out.push_str(&format!(
        r#"<hp:subList id="" textDirection="HORIZONTAL" lineWrap="{line_wrap}" vertAlign="{vert_align}" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">"#,
    ));
    for (i, p) in cell.paragraphs.iter().enumerate() {
        emit_paragraph(p, out, i as u32, bin_lookup, None);
    }
    out.push_str("</hp:subList>");

    out.push_str(&format!(
        r#"<hp:cellAddr colAddr="{c}" rowAddr="{r}"/>"#,
        c = cell.col,
        r = cell.row,
    ));
    out.push_str(&format!(
        r#"<hp:cellSpan colSpan="{cs}" rowSpan="{rs}"/>"#,
        cs = cell.col_span,
        rs = cell.row_span,
    ));
    out.push_str(&format!(
        r#"<hp:cellSz width="{w}" height="{h}"/>"#,
        w = cell.width_hwpu,
        h = cell.height_hwpu,
    ));
    // `<hp:cellMargin>` — Hancom-authored cells always carry this.
    // Use IR padding when it's nonzero; otherwise fall back to
    // Hancom's standard 510 (left/right) / 141 (top/bottom) HWPU.
    let pad = cell.padding_hwpu;
    // A zero from an HWP5 cell is an authored zero, not "unset".
    // All ones means "none of its own"; HWPX spells that in 32 bits.
    let or = |v: u16, default: u32| match v {
        u16::MAX => u32::MAX,
        0 if !hwp5_source => default,
        _ => v as u32,
    };
    let pad_l = or(pad[0], 510);
    let pad_r = or(pad[1], 510);
    let pad_t = or(pad[2], 141);
    let pad_b = or(pad[3], 141);
    out.push_str(&format!(
        r#"<hp:cellMargin left="{l}" right="{r}" top="{t}" bottom="{b}"/>"#,
        l = pad_l,
        r = pad_r,
        t = pad_t,
        b = pad_b,
    ));

    out.push_str("</hp:tc>");
}

/// Emit a text box: its shell with the paragraphs put back in. A shell
/// that doesn't fit the bodies (hand-written Markdown) is replaced by
/// a plain box, so the text is never the part that goes missing.
fn emit_text_box(b: &TextBoxControl, out: &mut String, bin_lookup: &BinLookup) {
    let default;
    let shell = if b.shell.len() == b.bodies.len() + 1 {
        &b.shell
    } else {
        let mut s = super::shape::default_shell();
        for _ in 1..b.bodies.len() {
            s.insert(1, String::new());
        }
        default = s;
        &default
    };
    for (i, part) in shell.iter().enumerate() {
        out.push_str(part);
        for (k, p) in b.bodies.get(i).into_iter().flatten().enumerate() {
            emit_paragraph(p, out, k as u32, bin_lookup, None);
        }
    }
}

/// Emit `<hp:pic>`: the element it came as, brought in line with the
/// typed fields, or a plain inline picture when there is none.
fn emit_picture(pic: &PictureControl, out: &mut String, bin_lookup: &BinLookup) {
    // The manifest stem (`image1`, `BIN0001`, …) for this picture.
    let bin_ref = || {
        let known = bin_lookup.get(&pic.bin_id).cloned();
        known.unwrap_or_else(|| format!("image{}", pic.bin_id))
    };
    let mut shell = pic.shell.clone();
    if shell.is_empty() {
        shell.push(plain_picture(pic, &bin_ref()));
    } else {
        let (bin_id, w, h) = super::section_xml::picture_basics(&shell);
        if bin_id != pic.bin_id || bin_lookup.contains_key(&pic.bin_id) {
            super::shape::set_attr(&mut shell, "hc:img", "binaryItemIDRef", |_| Some(bin_ref()));
        }
        if (w, h) != (pic.width_hwpu, pic.height_hwpu) {
            super::shape::resize_picture(&mut shell, (w, h), (pic.width_hwpu, pic.height_hwpu));
        }
    }
    if shell.len() < 2 && !pic.caption.is_empty() {
        super::shape::open_caption(&mut shell, pic.width_hwpu);
    }
    for (i, part) in shell.iter().enumerate() {
        out.push_str(part);
        if i == 0 && shell.len() > 1 {
            for (k, p) in pic.caption.iter().enumerate() {
                emit_paragraph(p, out, k as u32, bin_lookup, None);
            }
        }
    }
}

/// `<hp:pic>` from the bare minimum, the rest filled in with what
/// Hancom writes, so viewers neither drop it nor draw it zero-sized.
fn plain_picture(pic: &PictureControl, bin_ref: &str) -> String {
    let w = pic.width_hwpu.max(1);
    let h = pic.height_hwpu.max(1);
    // Each `<hp:pic>` needs a globally-unique `id` — Hancom-authored
    // docs use large random integers (the GSO instance id) and some
    // viewers cross-reference them when laying out multiple pictures
    // on a page. Derive a deterministic non-zero id from `bin_id`
    // (offset to keep small ids out of the `0` collision space and
    // out of the run-charPr / paraPr IDRef numeric range).
    let pic_id: u32 = 1_000_000 + pic.bin_id as u32;
    let instid: u32 = 2_000_000 + pic.bin_id as u32;
    format!(
        concat!(
            r#"<hp:pic id="{pic_id}" zOrder="0" numberingType="PICTURE" "#,
            r#"textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" "#,
            r#"dropcapstyle="None" href="" groupLevel="0" instid="{instid}" "#,
            r#"reverse="0">"#,
            r#"<hp:offset x="0" y="0"/>"#,
            r#"<hp:orgSz width="{w}" height="{h}"/>"#,
            r#"<hp:curSz width="{w}" height="{h}"/>"#,
            r#"<hp:flip horizontal="0" vertical="0"/>"#,
            r#"<hp:rotationInfo angle="0" centerX="0" centerY="0" rotateimage="1"/>"#,
            r#"<hp:renderingInfo>"#,
            r#"<hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>"#,
            r#"<hc:scaMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>"#,
            r#"<hc:rotMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>"#,
            r#"</hp:renderingInfo>"#,
            r#"<hc:img binaryItemIDRef="{bin}" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/>"#,
            r#"<hp:imgRect>"#,
            r#"<hc:pt0 x="0" y="0"/>"#,
            r#"<hc:pt1 x="{w}" y="0"/>"#,
            r#"<hc:pt2 x="{w}" y="{h}"/>"#,
            r#"<hc:pt3 x="0" y="{h}"/>"#,
            r#"</hp:imgRect>"#,
            r#"<hp:imgClip left="0" right="{w}" top="0" bottom="{h}"/>"#,
            r#"<hp:inMargin left="0" right="0" top="0" bottom="0"/>"#,
            r#"<hp:imgDim dimwidth="{w}" dimheight="{h}"/>"#,
            r#"<hp:effects/>"#,
            r#"<hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/>"#,
            r#"<hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" "#,
            r#"allowOverlap="1" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="PARA" "#,
            r#"vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/>"#,
            r#"<hp:outMargin left="0" right="0" top="0" bottom="0"/>"#,
            r#"</hp:pic>"#,
        ),
        w = w,
        h = h,
        bin = bin_ref,
        pic_id = pic_id,
        instid = instid,
    )
}

pub(crate) fn escape_xml(s: &str) -> String {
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

// `CharShapeRun` is used transitively via Paragraph fields; silence
// the "unused import" noise by taking a reference once.
#[allow(dead_code)]
fn _type_hint(_r: &CharShapeRun) {}

#[cfg(test)]
mod tests {
    use super::*;
    use hwp_transpiler_core::ir::{Control, ControlKind, LineSegment, Paragraph, Section, TableCell, TableControl};

    fn para_with_text(text: &str) -> Paragraph {
        Paragraph {
            text: text.into(),
            ..Paragraph::default()
        }
    }

    #[test]
    fn no_line_starts_past_the_text() {
        let lines = |text: &str, starts: &[u32]| {
            let mut p = para_with_text(text);
            p.line_segments = starts
                .iter()
                .map(|&text_start| LineSegment { text_start, ..LineSegment::default() })
                .collect();
            let mut out = String::new();
            render_linesegarray(&p, None, &mut out);
            out.matches("<hp:lineseg ").count()
        };
        assert_eq!(lines("가나다", &[0, 3]), 2);
        assert_eq!(lines("가나다", &[0, 4]), 0);
        // A tab takes 8.
        assert_eq!(lines("가\t나", &[0, 9]), 2);
        assert_eq!(lines("", &[0]), 1);
    }

    #[test]
    fn dangling_shape_refs_clamp_against_doc_bounds() {
        use hwp_transpiler_core::ir::{CharShapeRun, IrDocument};
        // Footer-less Markdown re-import: the records carry the
        // ORIGINAL document's ids while doc_info holds only the
        // 7-slot synthesised heading tables and no border fills.
        let mut doc = IrDocument::default();
        crate::import::style_synth::populate_heading_doc_info(&mut doc);
        let bounds = ShapeRefBounds::from_doc(&doc);

        let mut cell_para = para_with_text("cell");
        cell_para.header.para_shape_id = 21; // dangling
        let table = TableControl {
            rows: 1,
            cols: 1,
            row_cell_counts: vec![1],
            border_fill_id: 3, // dangling
            cells: vec![TableCell {
                col: 0,
                row: 0,
                col_span: 1,
                row_span: 1,
                border_fill_id: 4, // dangling
                paragraphs: vec![cell_para],
                ..TableCell::default()
            }],
            ..TableControl::default()
        };
        let mut p = para_with_text("body");
        p.header.para_shape_id = 20; // dangling
        p.char_shape_runs.push(CharShapeRun { start: 0, char_shape_id: 8 }); // dangling
        let mut valid = para_with_text("ok");
        valid.header.para_shape_id = 3; // in range — must survive
        valid.char_shape_runs.push(CharShapeRun { start: 0, char_shape_id: 5 });
        let mut host = Paragraph::default();
        host.controls.push(Control {
            kind: ControlKind::Table(table),
            ..Control::default()
        });
        let mut s = Section::default();
        s.paragraphs.extend([p, valid, host]);

        let xml = write_section_xml(&s, &[], &bounds).expect("emit");
        let xml = std::str::from_utf8(&xml).unwrap();
        assert!(!xml.contains(r#"paraPrIDRef="20""#), "got: {xml}");
        assert!(!xml.contains(r#"paraPrIDRef="21""#), "got: {xml}");
        assert!(!xml.contains(r#"charPrIDRef="8""#), "got: {xml}");
        assert!(!xml.contains(r#"borderFillIDRef="3""#), "got: {xml}");
        assert!(!xml.contains(r#"borderFillIDRef="4""#), "got: {xml}");
        // Dangling table fills land on the solid skeleton entry.
        assert!(xml.contains(r#"borderFillIDRef="1""#), "got: {xml}");
        // In-range ids pass through untouched.
        assert!(xml.contains(r#"paraPrIDRef="3""#), "got: {xml}");
        assert!(xml.contains(r#"charPrIDRef="5""#), "got: {xml}");
    }

    #[test]
    fn empty_section_wraps_in_sec_element() {
        let s = Section::default();
        let xml = write_section_xml(&s, &[], &ShapeRefBounds::unbounded()).expect("emit");
        let s = std::str::from_utf8(&xml).expect("utf8");
        assert!(s.contains("<hs:sec "));
        assert!(s.contains("</hs:sec>"));
    }

    #[test]
    fn paragraph_emits_hp_p_with_run_and_t() {
        let mut s = Section::default();
        s.paragraphs.push(para_with_text("Hello"));
        let xml = write_section_xml(&s, &[], &ShapeRefBounds::unbounded()).expect("emit");
        let s = std::str::from_utf8(&xml).unwrap();
        assert!(s.contains("<hp:p "));
        assert!(s.contains(r#"<hp:run charPrIDRef="0">"#));
        assert!(s.contains("<hp:t>Hello</hp:t>"));
    }

    #[test]
    fn special_chars_are_escaped() {
        let mut s = Section::default();
        s.paragraphs
            .push(para_with_text(r#"A<b> & "quoted" O'Brien"#));
        let xml = write_section_xml(&s, &[], &ShapeRefBounds::unbounded()).expect("emit");
        let s = std::str::from_utf8(&xml).unwrap();
        assert!(s.contains("A&lt;b&gt; &amp; &quot;quoted&quot; O&#39;Brien"));
        assert!(!s.contains("<b>"));
    }

    #[test]
    fn newlines_become_line_break_elements() {
        let mut s = Section::default();
        s.paragraphs.push(para_with_text("line1\nline2"));
        let xml = write_section_xml(&s, &[], &ShapeRefBounds::unbounded()).expect("emit");
        let s = std::str::from_utf8(&xml).unwrap();
        assert!(s.contains("<hp:t>line1<hp:lineBreak/>line2</hp:t>"));
    }

    #[test]
    fn table_emits_tbl_tr_tc_subList_cellAddr() {
        let cell = TableCell {
            col: 0,
            row: 0,
            col_span: 1,
            row_span: 1,
            width_hwpu: 100,
            height_hwpu: 50,
            paragraphs: vec![para_with_text("cell")],
            ..TableCell::default()
        };
        let t = TableControl {
            rows: 1,
            cols: 1,
            cells: vec![cell],
            ..TableControl::default()
        };
        let mut s = Section::default();
        s.paragraphs.push(Paragraph {
            controls: vec![Control {
                kind: ControlKind::Table(t),
                ..Default::default()
            }],
            ..Paragraph::default()
        });
        let xml = write_section_xml(&s, &[], &ShapeRefBounds::unbounded()).expect("emit");
        let s = std::str::from_utf8(&xml).unwrap();
        assert!(s.contains(r#"<hp:tbl id="0""#));
        assert!(s.contains(r#"rowCnt="1" colCnt="1""#));
        assert!(s.contains("<hp:tr>"));
        assert!(s.contains(r#"<hp:tc "#));
        assert!(s.contains(r#"<hp:subList "#));
        assert!(s.contains("<hp:t>cell</hp:t>"));
        assert!(s.contains(r#"<hp:cellAddr colAddr="0" rowAddr="0"/>"#));
        assert!(s.contains(r#"<hp:cellSpan colSpan="1" rowSpan="1"/>"#));
        assert!(s.contains(r#"<hp:cellSz width="100" height="50"/>"#));
    }

    #[test]
    fn merged_cell_spans_survive() {
        let cell = TableCell {
            col: 0,
            row: 0,
            col_span: 2,
            row_span: 3,
            paragraphs: vec![para_with_text("m")],
            ..TableCell::default()
        };
        let t = TableControl {
            rows: 3,
            cols: 2,
            cells: vec![cell],
            ..TableControl::default()
        };
        let mut s = Section::default();
        s.paragraphs.push(Paragraph {
            controls: vec![Control {
                kind: ControlKind::Table(t),
                ..Default::default()
            }],
            ..Paragraph::default()
        });
        let xml = write_section_xml(&s, &[], &ShapeRefBounds::unbounded()).expect("emit");
        let s = std::str::from_utf8(&xml).unwrap();
        assert!(s.contains(r#"colSpan="2" rowSpan="3""#));
    }
}
