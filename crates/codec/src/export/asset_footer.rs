//! Shared asset-footer renderer used by both Markdown emit paths
//! (LLM record format and human-readable CommonMark).
//!
//! Output shape — same on both sides so the importer can ride one
//! parser:
//!
//! ```text
//! <!-- hwp-transpiler: assets -->
//!
//! ASSET[id=asset-1,bin_id=1,mime=image/png,width=283,height=189,dpi=72]
//! DATA: data:image/png;base64,iVBORw0K…
//!
//! ASSET[id=asset-2,…]
//! DATA: …
//! ```
//!
//! With `MdOptions::asset_mode == None` the human renderer writes no
//! footer. The LLM one does, without the images: what the document
//! looks like (`DOC_INFO`, `header.xml`, …) is not a picture, and
//! without it every table and paragraph loses its format. It sits in
//! the one file there is, so its data is deflated.

use std::io::Write as _;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use flate2::{write::DeflateEncoder, Compression};
use hwp_transpiler_core::ir::IrDocument;

use crate::asset_pipeline::{encode_for_md, EncodeOpts};

use super::markdown::{AssetMode, MdOptions};

/// Stamped above the table so the importer can locate where the
/// asset registry begins. Mirrors the format-dispatch comment.
pub const FORMAT_HEADER_ASSETS: &str = "<!-- hwp-transpiler: assets -->";

/// Build the footer block: encoded picture assets plus
/// per-section verbatim XML bytes (base64). Empty string when
/// `doc.bin_data` is empty *and* no `Section::stream_bytes` cache
/// exists — that lets the caller emit unconditionally without
/// ending up with a stranded marker.
///
/// Section bytes ride in the same footer because they share the
/// same "binary metadata, drop into a separate companion in split
/// mode so it doesn't bloat the LLM context" property — keeping
/// them in one place means a single parser handles both.
/// Cheap mirror of `render_assets_block`'s empty-return check, so
/// the LLM emitter can pick the right asset-mode stamp without
/// paying for the base64 encode. `true` means a Split export would
/// yield no companion file at all.
pub fn assets_block_is_empty(doc: &IrDocument) -> bool {
    doc.bin_data.is_empty()
        && !doc
            .sections
            .iter()
            .any(|s| s.stream_bytes.as_ref().map(|b| !b.is_empty()).unwrap_or(false))
        && !doc.unknown_streams.iter().any(|(_, b)| !b.is_empty())
        && !doc_info_has_content(&doc.doc_info)
        && crate::xml_parts::collect(&doc.sections).is_empty()
}

/// A `DATA:` line and the blank one after it.
/// The XML behind the body's `xml=` and `ctrls=` keys, as one JSON
/// object from key to fragment. There may be several of these records.
pub(crate) fn push_xml_parts(out: &mut String, parts: &crate::xml_parts::Parts, deflate: bool) {
    if let Ok(json) = serde_json::to_vec(parts) {
        out.push_str(&format!("XML_PARTS[count={}]\n", parts.len()));
        push_data(out, "application/octet-stream", &json, deflate);
    }
}

fn push_data(out: &mut String, mime: &str, bytes: &[u8], deflate: bool) {
    let deflated = deflate.then(|| {
        let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
        e.write_all(bytes).and_then(|()| e.finish()).ok()
    });
    let (encoding, bytes) = match deflated.as_ref().and_then(Option::as_ref) {
        Some(d) => ("deflate;base64", d.as_slice()),
        None => ("base64", bytes),
    };
    out.push_str(&format!("DATA: data:{mime};{encoding},"));
    STANDARD.encode_string(bytes, out);
    out.push_str("\n\n");
}

pub fn render_assets_block(doc: &IrDocument, opts: &MdOptions) -> String {
    const BYTES: &str = "application/octet-stream";
    let no_images = opts.asset_mode == AssetMode::None && opts.llm.is_some();
    let encoded = encode_for_md(
        if no_images { &[] } else { &doc.bin_data },
        &EncodeOpts {
            dpi: opts.asset_dpi,
        },
    );
    let has_section_bytes = doc
        .sections
        .iter()
        .any(|s| s.stream_bytes.as_ref().map(|b| !b.is_empty()).unwrap_or(false));
    let has_unknown_streams = doc
        .unknown_streams
        .iter()
        .any(|(_, b)| !b.is_empty());
    let has_doc_info = doc_info_has_content(&doc.doc_info);
    let xml_parts = crate::xml_parts::collect(&doc.sections);
    if encoded.is_empty()
        && !has_section_bytes
        && !has_unknown_streams
        && !has_doc_info
        && xml_parts.is_empty()
    {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(FORMAT_HEADER_ASSETS);
    out.push('\n');
    out.push('\n');
    for asset in &encoded {
        let bin = asset
            .bin_id
            .map(|n| n.to_string())
            .unwrap_or_else(|| asset.source_id.clone());
        let dims = match (asset.width, asset.height) {
            (Some(w), Some(h)) => format!(",width={w},height={h}"),
            _ => String::new(),
        };
        let dpi_attr = match opts.asset_dpi {
            Some(n) => format!(",dpi={n}"),
            None => String::new(),
        };
        out.push_str(&format!(
            "ASSET[id={id},bin_id={bin},mime={mime}{dims}{dpi_attr},source_id={src}]\n",
            id = asset.asset_id,
            mime = asset.mime,
            src = asset.source_id,
        ));
        out.push_str("DATA: ");
        out.push_str(&asset.data_uri);
        out.push_str("\n\n");
    }
    // Per-section verbatim XML bytes. Round-trip through MD then
    // back through the writer reproduces the original section
    // byte-equal (modulo any IR-side mutation that's already
    // invalidated `stream_bytes` upstream). Critical for viewers
    // that depend on `<hp:linesegarray>` / `<hp:secPr>` /
    // paragraph layout metadata the typed parser doesn't decode.
    // Editable mode omits these so the writer rebuilds each section
    // from the (edited) paragraph records instead of replaying the
    // frozen original bytes verbatim.
    if !opts.skip_section_bytes {
        for (idx, section) in doc.sections.iter().enumerate() {
            let Some(bytes) = section.stream_bytes.as_ref() else {
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            out.push_str(&format!(
                "SECTION_BYTES[id=section-{idx},len={len}]\n",
                len = bytes.len(),
            ));
            push_data(&mut out, BYTES, bytes, no_images);
        }
    } else if opts.llm.is_some() {
        // Rebuilt sections break their lines where the source does,
        // but for the paragraphs that were edited.
        for (idx, section) in doc.sections.iter().enumerate() {
            let lines = crate::line_layout::collect(section);
            if !lines.is_empty() {
                out.push_str(&format!("LINE_LAYOUT[id=section-{idx},count={}]\n", lines.len()));
                push_data(&mut out, BYTES, crate::line_layout::encode(&lines).as_bytes(), true);
            }
        }
    }
    // What the edit colour's shape takes the place of in edited records.
    if opts.llm.as_ref().is_some_and(|l| l.edit_color.is_some()) {
        let shapes = crate::edit_color::encode(&super::markdown_llm::render_body(doc, opts));
        out.push_str(&format!("RECORD_SHAPES[count={}]\n", shapes.lines().count()));
        push_data(&mut out, BYTES, shapes.as_bytes(), true);
    }
    if !xml_parts.is_empty() {
        push_xml_parts(&mut out, &xml_parts, no_images);
    }
    // Verbatim non-section / non-BinData / non-mimetype streams —
    // META-INF/container.rdf, META-INF/manifest.xml, Preview/*,
    // settings.xml, version.xml. Hancom viewers refuse to render
    // pictures / line layout when these are missing, so the MD
    // round-trip has to ride them along.
    for (name, bytes) in doc.unknown_streams.iter() {
        // The thumbnail is a picture as well.
        if bytes.is_empty() || no_images && name.contains("PrvImage") {
            continue;
        }
        out.push_str(&format!(
            "UNKNOWN_STREAM[name={name},len={len}]\n",
            name = name,
            len = bytes.len(),
        ));
        push_data(&mut out, BYTES, bytes, no_images);
    }

    // DocInfo (font_faces / border_fills / char_shapes / para_shapes /
    // styles / properties) as a JSON blob. HWP5 sources don't ship a
    // `Contents/header.xml` for the importer to reparse, so without
    // this record the round-trip drops every charShape/paraShape and
    // every paragraph collapses to default `paraPrIDRef="0"`. Emitted
    // verbatim, opaque to LLM editors — body text/structural records
    // are what the LLM mutates, doc_info is layout metadata that just
    // needs to survive.
    if has_doc_info {
        if let Ok(json) = serde_json::to_vec(&doc.doc_info) {
            out.push_str(&format!("DOC_INFO[len={len}]\n", len = json.len()));
            push_data(&mut out, "application/json", &json, no_images);
        }
    }

    out
}

/// `true` when any DocInfo field carries data the importer needs to
/// preserve — typed shape tables, font face entries, border fills,
/// styles, or non-zero document properties. An entirely-default
/// `DocInfo` (e.g. plain MD-only flow with no HWP source) skips the
/// emit so the footer stays compact.
fn doc_info_has_content(info: &hwp_transpiler_core::ir::DocInfo) -> bool {
    !info.char_shapes.is_empty()
        || !info.para_shapes.is_empty()
        || !info.styles.is_empty()
        || !info.border_fills.is_empty()
        || !info.font_faces.hangul.is_empty()
        || !info.font_faces.latin.is_empty()
        || !info.font_faces.hanja.is_empty()
        || !info.font_faces.japanese.is_empty()
        || !info.font_faces.other.is_empty()
        || !info.font_faces.symbol.is_empty()
        || !info.font_faces.user.is_empty()
        || !info.bin_data.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hwp_transpiler_core::ir::BinaryEntry;
    use std::io::Cursor;

    fn solid_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::new(w, h));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn doc_with_image() -> IrDocument {
        let mut doc = IrDocument::default();
        doc.bin_data.push(BinaryEntry {
            id: "image1.png".into(),
            mime: Some("image/png".into()),
            bytes: solid_png(40, 20),
        });
        doc
    }

    #[test]
    fn empty_doc_emits_empty_string() {
        let doc = IrDocument::default();
        let opts = MdOptions {
            asset_dpi: Some(72),
            ..MdOptions::default()
        };
        assert_eq!(render_assets_block(&doc, &opts), "");
    }

    #[test]
    fn emits_marker_and_one_asset_block() {
        let doc = doc_with_image();
        let opts = MdOptions {
            asset_dpi: Some(72),
            ..MdOptions::default()
        };
        let body = render_assets_block(&doc, &opts);
        assert!(body.contains(FORMAT_HEADER_ASSETS));
        assert!(body.contains("ASSET[id=asset-1,bin_id=1,mime=image/png"));
        assert!(body.contains("DATA: data:image/png;base64,"));
        assert!(body.contains("source_id=image1.png"));
    }

    #[test]
    fn dpi_attr_is_emitted_when_set() {
        let doc = doc_with_image();
        let opts = MdOptions {
            asset_dpi: Some(36),
            ..MdOptions::default()
        };
        let body = render_assets_block(&doc, &opts);
        assert!(body.contains(",dpi=36"));
    }

    #[test]
    fn dpi_omitted_when_none() {
        let doc = doc_with_image();
        let opts = MdOptions {
            asset_dpi: None,
            ..MdOptions::default()
        };
        let body = render_assets_block(&doc, &opts);
        assert!(!body.contains(",dpi="));
    }
}
