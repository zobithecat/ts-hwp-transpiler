//! LLM-mode Markdown → [`IrDocument`] importer.
//!
//! Inverse of `export::markdown_llm`. The LLM emit path produces a
//! line-record format that's still UTF-8 Markdown but record-shaped
//! rather than prose-shaped:
//!
//! ```text
//! SECTION[id=sec-0]
//!
//! PARAGRAPH[id=par-s0-p0]
//! TEXT: 본문 단락 텍스트.
//!
//! TABLE[id=tbl-s0-p1-c0,rows=3,cols=2,kind=schedule]
//! CELL[id=cell-…,row=0,col=0,rowspan=1,colspan=1,role=header]
//! TEXT[par-…-r0c0-p0]: 항목
//! …
//! END TABLE[tbl-s0-p1-c0]
//! ```
//!
//! GFM tables go through `import::markdown::from_markdown`; this path
//! handles the alternative LLM emit. `from_llm_markdown` is the
//! direct entrypoint; `markdown::from_markdown` auto-detects via the
//! leading `SECTION[id=` sigil and routes here.
//!
//! `EQUATION`, `TEXTBOX` and `TABLE` / `FIGURE[…,inline=1]` records
//! attach to the paragraph before them; a U+FFFC in its text says where.
//! Any other `TABLE` or `FIGURE` gets a paragraph of its own. A
//! `CAPTION[…,body=1]` goes to the picture before it; the text of one
//! without it (HWP5 sources) becomes a paragraph. `LATEX`, a rendering
//! of the `SCRIPT` lines that hold the equation itself, is ignored.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Read as _;

use hwp_transpiler_core::ir::{
    CharShapeRun, Control, ControlKind, EquationControl, InlineXml, IrDocument, IrError,
    LineSegment, Paragraph, ParagraphHeader, PictureControl, Section, TableCell, TableControl, TextBoxControl,
};

use crate::asset_pipeline::decode_data_uri_to_binary_entry;
use crate::inline_objects::{decode_shell, parse_layout_attr};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use flate2::read::DeflateDecoder;

/// Decode the `data:application/octet-stream;base64,…` URI emitted
/// alongside `SECTION_BYTES` records. Returns `None` for any non-
/// base64 / non-data scheme — the caller drops the section bytes
/// silently in that case rather than corrupting `stream_bytes`.
fn decode_octet_stream_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("data:")?;
    let (header, payload) = rest.split_once(',')?;
    let (_mime, encoding) = header
        .split_once(';')
        .map(|(m, e)| (m.trim(), e.trim()))
        .unwrap_or((header.trim(), ""));
    match encoding {
        "base64" => STANDARD.decode(payload).ok(),
        "deflate;base64" => {
            let mut out = Vec::new();
            DeflateDecoder::new(STANDARD.decode(payload).ok()?.as_slice())
                .read_to_end(&mut out)
                .ok()?;
            Some(out)
        }
        _ => None,
    }
}

/// Returns true when `src` is recognisably the LLM-mode export
/// format. Uses the sigil our exporter emits at the top of every
/// document — `SECTION[id=sec-…]` as the first non-blank line.
pub fn looks_like_llm_format(src: &str) -> bool {
    src.lines()
        .map(|l| l.trim_start())
        .find(|l| !l.is_empty())
        .map(|l| l.starts_with("SECTION[id="))
        .unwrap_or(false)
}

/// Parse the LLM-mode export back into an `IrDocument`. Always
/// produces at least one section (matching the empty-input behaviour
/// of `from_markdown`).
pub fn from_llm_markdown(src: &str) -> Result<IrDocument, IrError> {
    let shapes = src
        .split_once("\nRECORD_SHAPES[")
        .and_then(|(_, rest)| rest.lines().find_map(|l| l.trim().strip_prefix("DATA: ")))
        .and_then(|uri| decode_octet_stream_data_uri(uri.trim()))
        .and_then(|b| String::from_utf8(b).ok())
        .map(|text| crate::edit_color::decode(&text))
        .unwrap_or_default();
    let (src, edit_colors) = crate::edit_color::resolve(src, &shapes);
    let src = src.as_ref();

    let mut doc = IrDocument::default();
    // Same 7-slot heading/styles/charShape table the GFM importer
    // builds, so heading round-trip is consistent across both MD
    // import paths and the HWPX writer's surgical rewriter has the
    // shapes to splice into the bundled skeleton.
    super::style_synth::populate_heading_doc_info(&mut doc);

    let mut sections: Vec<Section> = Vec::new();
    let mut current = Section::default();
    let mut state = State::Idle;
    // True once we've crossed `<!-- hwp-transpiler: assets -->`. From
    // that point on, body-level records (FIGURE / TABLE / PARAGRAPH)
    // stop landing into the section and ASSET / DATA pairs flow into
    // `doc.bin_data` instead.
    let mut in_assets = false;
    let mut pending_asset: Option<PendingAsset> = None;
    // When a `SECTION_BYTES[id=section-N,…]` record is seen, the
    // following `DATA:` line decodes into `sections[N].stream_bytes`.
    // Mutually exclusive with `pending_asset` — both branches read
    // the next DATA line from the same handler.
    let mut pending_section_idx: Option<usize> = None;
    // Same handoff for `UNKNOWN_STREAM[name=…,…]` — the bytes that
    // follow restore `doc.unknown_streams[name]` so non-section
    // ZIP entries (META-INF/, settings.xml, version.xml, Preview/)
    // round-trip verbatim.
    let mut pending_stream_name: Option<String> = None;
    // `DOC_INFO[len=N]` followed by a JSON `DATA:` line restores the
    // entire `doc.doc_info` (font_faces / border_fills / char_shapes /
    // para_shapes / styles / properties). HWP5 sources don't carry a
    // `Contents/header.xml` for the post-loop reparse to feed off, so
    // without this record every paragraph collapses to default
    // `paraPrIDRef="0"` after round-trip.
    let mut pending_doc_info = false;
    // `XML_PARTS` and the fragments its `DATA:` line held.
    let mut pending_xml_parts = false;
    // The section a `LINE_LAYOUT` record is for, and all of them.
    let mut pending_lines: Option<usize> = None;
    let mut line_layouts: Vec<(usize, crate::line_layout::Lines)> = Vec::new();
    let mut xml_parts = crate::xml_parts::Parts::new();
    // `style=` indexes the source's style table; it says nothing about
    // the synthesised one a text-only import gets.
    let styled = src.contains("\nDOC_INFO[") || src.contains("UNKNOWN_STREAM[name=Contents/header.xml");
    // `Some(n)` right after an EQUATION record: n SCRIPT lines read.
    let mut script_lines: Option<usize> = None;
    // The export says it lists equations and text boxes (`objects=`).
    let mut objects_listed = false;
    // Same for captions, and for boxed digits written as they are.
    let mut captions_listed = false;
    let mut raw_glyphs = false;

    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed == "<!-- hwp-transpiler: assets -->" {
            // Flush any in-flight body state and switch to footer
            // mode. Subsequent SECTION[ markers (defensive) are
            // ignored — assets aren't sectioned.
            flush_state(&mut state, &mut current);
            sections.push(std::mem::take(&mut current));
            state = State::Idle;
            in_assets = true;
            continue;
        }

        if in_assets {
            if trimmed.starts_with("LINE_LAYOUT[") {
                pending_lines = parse_attrs(trimmed)
                    .0
                    .get("id")
                    .and_then(|s| s.strip_prefix("section-")?.parse().ok());
                continue;
            }
            if trimmed.starts_with("XML_PARTS[") {
                pending_xml_parts = true;
                pending_asset = None;
                pending_section_idx = None;
                pending_stream_name = None;
                pending_doc_info = false;
                continue;
            }
            if trimmed.starts_with("ASSET[") {
                let attrs = parse_attrs(trimmed);
                let bin_id = attrs.get_int("bin_id").map(|n| n.clamp(0, u16::MAX as i64) as u16);
                let source_id = attrs
                    .0
                    .get("source_id")
                    .cloned()
                    .or_else(|| {
                        // Fall back to a sensible default name when the exporter
                        // didn't stamp one. HWPX convention.
                        bin_id.map(|n| format!("image{n}.png"))
                    })
                    .unwrap_or_default();
                pending_asset = Some(PendingAsset { bin_id, source_id });
                pending_section_idx = None;
                pending_doc_info = false;
                continue;
            }
            if trimmed.starts_with("SECTION_BYTES[") {
                let attrs = parse_attrs(trimmed);
                // id="section-N" → N
                pending_section_idx = attrs
                    .0
                    .get("id")
                    .and_then(|s| s.strip_prefix("section-"))
                    .and_then(|s| s.parse::<usize>().ok());
                pending_asset = None;
                pending_stream_name = None;
                pending_doc_info = false;
                continue;
            }
            if trimmed.starts_with("UNKNOWN_STREAM[") {
                let attrs = parse_attrs(trimmed);
                pending_stream_name = attrs.0.get("name").cloned();
                pending_asset = None;
                pending_section_idx = None;
                pending_doc_info = false;
                continue;
            }
            if trimmed.starts_with("DOC_INFO[") {
                pending_doc_info = true;
                pending_asset = None;
                pending_section_idx = None;
                pending_stream_name = None;
                continue;
            }
            if let Some(uri) = trimmed.strip_prefix("DATA: ") {
                if let Some(idx) = pending_lines.take() {
                    if let Some(text) = decode_octet_stream_data_uri(uri.trim())
                        .and_then(|b| String::from_utf8(b).ok())
                    {
                        line_layouts.push((idx, crate::line_layout::decode(&text)));
                    }
                } else if std::mem::take(&mut pending_xml_parts) {
                    if let Some(bytes) = decode_octet_stream_data_uri(uri.trim()) {
                        xml_parts.extend(serde_json::from_slice::<crate::xml_parts::Parts>(&bytes).unwrap_or_default());
                    }
                } else if let Some(p) = pending_asset.take() {
                    if let Some(entry) = decode_data_uri_to_binary_entry(uri.trim(), &p.source_id) {
                        doc.bin_data.push(entry);
                    }
                } else if let Some(idx) = pending_section_idx.take() {
                    if let Some(bytes) = decode_octet_stream_data_uri(uri.trim()) {
                        if let Some(section) = sections.get_mut(idx) {
                            section.stream_bytes = Some(bytes);
                        }
                    }
                } else if let Some(name) = pending_stream_name.take() {
                    if let Some(bytes) = decode_octet_stream_data_uri(uri.trim()) {
                        doc.unknown_streams.insert(name, bytes);
                    }
                } else if std::mem::take(&mut pending_doc_info) {
                    if let Some(bytes) = decode_octet_stream_data_uri(uri.trim()) {
                        if let Ok(info) = serde_json::from_slice::<
                            hwp_transpiler_core::ir::DocInfo,
                        >(&bytes)
                        {
                            doc.doc_info = info;
                        }
                    }
                }
                continue;
            }
            // Other lines in footer (blank, comments) — ignore.
            continue;
        }

        if trimmed == "SCRIPT:" || trimmed.starts_with("SCRIPT: ") {
            if let Some(n) = &mut script_lines {
                let equation = last_paragraph(&mut state, &mut current)
                    .controls
                    .last_mut()
                    .map(|c| &mut c.kind);
                if let Some(ControlKind::Equation(eq)) = equation {
                    if *n > 0 {
                        eq.script.push('\n');
                    }
                    eq.script.push_str(trimmed.strip_prefix("SCRIPT: ").unwrap_or(""));
                    *n += 1;
                }
            }
            continue;
        }
        script_lines = None;

        if trimmed.starts_with("EQUATION[") {
            let attrs = parse_attrs(trimmed);
            let eq = EquationControl {
                script: String::new(),
                font: attrs.0.get("font").cloned(),
                size_hwpu: attrs.get_int("size_hwpu").unwrap_or(0) as i32,
                layout: attrs.0.get("layout").and_then(|v| parse_layout_attr(v)),
                baseline: attrs.get_int("base").unwrap_or(0) as i32,
                color: attrs.get_int("color").unwrap_or(0) as u32,
                version: attrs.0.get("version").cloned(),
                line_mode: attrs.get_int("line").unwrap_or(0) != 0,
            };
            last_paragraph(&mut state, &mut current).controls.push(Control {
                kind: ControlKind::Equation(eq),
                caption_text: None,
            });
            script_lines = Some(0);
            continue;
        }

        if trimmed.starts_with("TEXTBOX[") {
            // Settle the paragraph the box hangs in, then collect the
            // box like a table of one cell per text body.
            last_paragraph(&mut state, &mut current);
            let attrs = parse_attrs(trimmed);
            let builder = LlmTableBuilder {
                shell: Some(attrs.0.get("shell").and_then(|v| decode_shell(v)).unwrap_or_default()),
                pending: Some(PendingCell::default()),
                ..LlmTableBuilder::default()
            };
            match &mut state {
                State::InTable(stack) => stack.push(builder),
                _ => state = State::InTable(vec![builder]),
            }
            continue;
        }

        if trimmed.starts_with("TEXTBOX_BODY[") {
            if let State::InTable(stack) = &mut state {
                if let Some(builder) = stack.last_mut().filter(|b| b.shell.is_some()) {
                    builder.flush_pending();
                    builder.pending = Some(PendingCell::default());
                }
            }
            continue;
        }

        if trimmed.starts_with("SECTION[") {
            // Flush prior pending state into the current section,
            // then push it (but only if it actually carries
            // anything — the first SECTION marker arrives before
            // any content, so an empty `current` here is the
            // leading buffer and would shift `SECTION_BYTES
            // [id=section-N]` indexing off by one).
            flush_state(&mut state, &mut current);
            if !current.paragraphs.is_empty() || current.stream_bytes.is_some() {
                sections.push(std::mem::take(&mut current));
            } else {
                current = Section::default();
            }
            let listed = parse_attrs(trimmed).0;
            objects_listed |= listed.contains_key("objects");
            captions_listed |= listed.contains_key("captions");
            raw_glyphs |= listed.contains_key("glyphs");
            // `sec_pr=<base64>` restores the source `<hp:secPr>`
            // verbatim so rebuilt sections keep the original page
            // geometry (margins decide body width → line wrapping).
            if let Some(b64) = parse_attrs(trimmed).0.get("sec_pr") {
                if let Some(xml) = STANDARD
                    .decode(b64)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                {
                    current.sec_pr_xml = Some(xml);
                }
            }
            state = State::Idle;
            continue;
        }

        if trimmed.starts_with("PARAGRAPH[") {
            flush_state(&mut state, &mut current);
            // Heading level can be supplied two ways:
            //   * Explicit `level=N` attribute on the PARAGRAPH
            //     record — preferred, requires exporter cooperation.
            //   * Markdown-style `# `…`###### ` text prefix on the
            //     following TEXT line — fallback for already-emitted
            //     docs that don't carry the attr.
            let attrs = parse_attrs(trimmed);
            let level = attrs.get_int("level").map(|n| n.clamp(0, 6) as u8);
            // `para_shape` / `char_shape` route the paragraph back to
            // the right slot in `doc_info.{para,char}_shapes`. Without
            // these every paragraph collapsed to slot 0 on round-trip
            // and HWP5-sourced layout was uniform across the doc.
            let para_shape = attrs
                .get_int("para_shape")
                .map(|n| n.clamp(0, u32::MAX as i64) as u32)
                .unwrap_or(0);
            let char_shape = attrs
                .get_int("char_shape")
                .map(|n| n.clamp(0, u32::MAX as i64) as u32)
                .unwrap_or(0);
            let line_segments = attrs
                .0
                .get("lineseg")
                .map(|v| crate::lineseg_codec::decode(v))
                .unwrap_or_default();
            let runs = attrs.0.get("runs").map(|v| parse_runs(v)).unwrap_or_default();
            state = State::ExpectingParagraphText {
                runs,
                explicit_level: level,
                para_shape_id: para_shape,
                char_shape_id: char_shape,
                line_segments,
                extras: Extras::parse(&attrs, styled),
            };
            continue;
        }

        if trimmed.starts_with("TABLE[") {
            let attrs = parse_attrs(trimmed);
            let mut builder = LlmTableBuilder::default();
            builder.border_fill_id = attrs.get_int("border_fill").unwrap_or(0).max(0) as u16;
            if let Some(margins) = attrs.0.get("in_margin") {
                let vals: Vec<i16> = margins
                    .split(':')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                if vals.len() == 4 {
                    builder.padding = [vals[0], vals[1], vals[2], vals[3]];
                }
            }
            builder.cell_spacing = attrs.get_int("cell_spacing").unwrap_or(0) as i16;
            builder.attribute = attrs.get_int("attr").unwrap_or(0) as u32;
            builder.no_adjust = attrs.get_int("no_adjust").unwrap_or(0) != 0;
            builder.locked = attrs.get_int("lock").unwrap_or(0) != 0;
            builder.xml = attrs.0.get("xml").cloned().unwrap_or_default();
            if let Some(v) = attrs.0.get("layout") {
                builder.layout = parse_layout_attr(v);
            }
            if attrs.get_int("inline").unwrap_or(0) != 0 {
                // Settle the paragraph the table hangs in first.
                last_paragraph(&mut state, &mut current);
                builder.inline = true;
                match &mut state {
                    State::InTable(stack) => stack.push(builder),
                    _ => state = State::InTable(vec![builder]),
                }
            } else if let State::InTable(stack) = &mut state {
                // Nested table — the exporter emits these inside the
                // owning CELL block. Push; END TABLE pops and attaches.
                // `anchor=ps:cs` carries the shape ids of the cell
                // paragraph the table hangs in.
                builder.anchor = Anchor::parse(&attrs, styled);
                stack.push(builder);
            } else {
                // A PARAGRAPH record immediately before TABLE is the
                // table's anchor: its shape ids describe the wrapper
                // paragraph the table lives in, not a blank line —
                // consume it instead of materialising an empty
                // paragraph via flush.
                if let State::ExpectingParagraphText {
                    para_shape_id: para_shape,
                    char_shape_id: char_shape,
                    line_segments,
                    extras,
                    runs,
                    ..
                } = std::mem::replace(&mut state, State::Idle)
                {
                    builder.anchor =
                        Some(Anchor { para_shape, char_shape, runs, line_segments, extras });
                }
                flush_state(&mut state, &mut current);
                state = State::InTable(vec![builder]);
            }
            continue;
        }

        if ["END TABLE", "END TEXTBOX", "END CAPTION"].iter().any(|end| trimmed.starts_with(end)) {
            if let State::InTable(stack) = &mut state {
                if let Some(builder) = stack.pop() {
                    close_builder(builder, stack.last_mut(), &mut current);
                    if stack.is_empty() {
                        state = State::Idle;
                    }
                }
            }
            continue;
        }

        if trimmed.starts_with("FIGURE[") {
            let attrs = parse_attrs(trimmed);
            let bin_id = attrs.get_int("bin_id").map(|n| n.clamp(0, u16::MAX as i64) as u16);
            let width_mm = attrs.get_int("width_mm").unwrap_or(0).max(0) as u32;
            let height_mm = attrs.get_int("height_mm").unwrap_or(0).max(0) as u32;
            // mm → HWPUNIT (7200 / 25.4 = ~283.46). Multiply via
            // f64 then round to keep the conversion symmetric with
            // the export side's `hwpunit_to_mm`.
            let width_hwpu = ((width_mm as f64) * 7200.0 / 25.4).round() as u32;
            let height_hwpu = ((height_mm as f64) * 7200.0 / 25.4).round() as u32;
            let picture = Control {
                kind: ControlKind::Picture(PictureControl {
                    bin_id: bin_id.unwrap_or(0),
                    width_hwpu,
                    height_hwpu,
                    shell: attrs.0.get("xml").cloned().into_iter().collect(),
                    caption: Vec::new(),
                }),
                caption_text: None,
            };
            if attrs.get_int("inline").unwrap_or(0) != 0 {
                last_paragraph(&mut state, &mut current).controls.push(picture);
                continue;
            }
            // A preceding PARAGRAPH record is this figure's anchor —
            // consume its shape ids for the wrapper instead of
            // materialising an empty paragraph. A figure inside a
            // CELL block must not terminate the table being built.
            let mut fig_anchor: Option<Anchor> = None;
            if matches!(state, State::ExpectingParagraphText { .. }) {
                if let State::ExpectingParagraphText {
                    para_shape_id: para_shape,
                    char_shape_id: char_shape,
                    line_segments,
                    extras,
                    runs,
                    ..
                } = std::mem::replace(&mut state, State::Idle)
                {
                    fig_anchor = Some(Anchor { para_shape, char_shape, runs, line_segments, extras });
                }
            }
            if !matches!(state, State::InTable(_)) {
                flush_state(&mut state, &mut current);
            }
            let mut wrapper = Paragraph::default();
            wrapper.text = "\u{FFFC}".into();
            wrapper.controls.push(picture);
            if let Some(anchor) = fig_anchor.or_else(|| Anchor::parse(&attrs, styled)) {
                anchor.apply(&mut wrapper);
            }
            if let State::InTable(stack) = &mut state {
                if let Some(builder) = stack.last_mut() {
                    builder.attach_paragraph(wrapper);
                }
            } else {
                current.paragraphs.push(wrapper);
            }
            continue;
        }

        if trimmed.starts_with("CAPTION[") {
            // With `body=1`, collect what follows like a one-cell table.
            if parse_attrs(trimmed).get_int("body").unwrap_or(0) != 0 {
                let builder = LlmTableBuilder {
                    caption: true,
                    pending: Some(PendingCell::default()),
                    ..LlmTableBuilder::default()
                };
                match &mut state {
                    State::InTable(stack) => stack.push(builder),
                    _ => state = State::InTable(vec![builder]),
                }
            }
            continue;
        }

        if trimmed.starts_with("CELL[") {
            let attrs = parse_attrs(trimmed);
            let row = attrs.get_int("row").unwrap_or(0) as u16;
            let col = attrs.get_int("col").unwrap_or(0) as u16;
            let row_span = attrs.get_int("rowspan").unwrap_or(1).max(1) as u16;
            let col_span = attrs.get_int("colspan").unwrap_or(1).max(1) as u16;
            let border_fill_id = attrs.get_int("border_fill").unwrap_or(1).max(0) as u16;
            let width_hwpu = attrs.get_int("width").unwrap_or(0).max(0) as u32;
            let height_hwpu = attrs.get_int("height").unwrap_or(0).max(0) as u32;
            let text_width_hwpu = attrs.get_int("text_width").unwrap_or(0).max(0) as u32;
            let property = attrs.get_int("prop").unwrap_or(0) as u32;
            let mut padding_hwpu = [0u16; 4];
            if let Some(v) = attrs.0.get("pad") {
                let n: Vec<u16> = v.split(':').filter_map(|s| s.trim().parse().ok()).collect();
                if n.len() == 4 {
                    padding_hwpu = [n[0], n[1], n[2], n[3]];
                }
            }
            if let State::InTable(stack) = &mut state {
                if let Some(builder) = stack.last_mut() {
                    builder.flush_pending();
                    builder.pending = Some(PendingCell {
                        row, col, row_span, col_span, border_fill_id,
                        width_hwpu, height_hwpu, text_width_hwpu,
                        property, padding_hwpu,
                        name: attrs.0.get("name").cloned(),
                    });
                }
            }
            continue;
        }

        if let Some(record) = parse_text_line(trimmed, styled) {
            let text = unescape_text(record.body);
            match &mut state {
                State::ExpectingParagraphText {
                    explicit_level,
                    para_shape_id,
                    char_shape_id,
                    line_segments,
                    extras,
                    runs,
                } => {
                    let (level, body) = resolve_heading(*explicit_level, &text);
                    let ps = *para_shape_id;
                    let cs = *char_shape_id;
                    // Top-level paragraphs carry layout on the PARAGRAPH
                    // record (the TEXT line is bare), so prefer the
                    // state's segments and fall back to any on the line.
                    let segs = if line_segments.is_empty() {
                        record.line_segments
                    } else {
                        std::mem::take(line_segments)
                    };
                    let mut p = make_paragraph(level, body, ps, cs, segs);
                    set_runs(&mut p, std::mem::take(runs));
                    std::mem::take(extras).apply(&mut p);
                    current.paragraphs.push(p);
                    state = State::Idle;
                }
                State::InTable(stack) => {
                    if let Some(builder) = stack.last_mut() {
                        builder.set_pending_text_with_shapes(
                            text,
                            record.para_shape,
                            record.char_shape,
                            record.line_segments,
                        );
                        if let Some(p) = builder
                            .cells
                            .last_mut()
                            .and_then(|c| c.paragraphs.last_mut())
                        {
                            set_runs(p, record.runs);
                            record.extras.apply(p);
                        }
                    }
                }
                State::Idle => {
                    // Bare TEXT without a preceding PARAGRAPH marker
                    // — treat as a body paragraph so prose isn't
                    // dropped on the floor.
                    let mut p = make_paragraph(0, text, record.para_shape, record.char_shape, record.line_segments);
                    set_runs(&mut p, record.runs);
                    record.extras.apply(&mut p);
                    current.paragraphs.push(p);
                }
            }
            continue;
        }
        // LATEX, BREAK… anything else falls through silently
        // for now.
    }

    flush_state(&mut state, &mut current);
    if !in_assets {
        // The assets-footer transition already pushed the body
        // section. A second push here would land an empty trailing
        // section.
        sections.push(current);
    }
    let _ = pending_asset; // drop in case ASSET[…] had no following DATA

    // Drop empty leading sections from the SECTION-flush boundary —
    // the loop pushes one Section per SECTION marker, so the first
    // entry is always the empty pre-section buffer.
    if sections.first().is_some_and(|s| s.paragraphs.is_empty())
        && sections.len() > 1
    {
        sections.remove(0);
    }
    if sections.is_empty() {
        sections.push(Section::default());
    }
    doc.sections = sections;
    for section in &mut doc.sections {
        crate::xml_parts::resolve(&mut section.paragraphs, &xml_parts);
    }
    for (idx, lines) in &line_layouts {
        if let Some(section) = doc.sections.get_mut(*idx) {
            crate::line_layout::restore(&mut section.paragraphs, lines, edit_colors.as_ref());
        }
    }

    if let Some(bytes) = doc.unknown_streams.get_mut("Contents/header.xml") {
        let repair = crate::export::markdown_llm::repair_edit_color_header;
        if let Some(xml) = std::str::from_utf8(bytes).ok().and_then(repair) {
            *bytes = xml.into_bytes();
        }
    }

    // Reparse the verbatim-restored Contents/header.xml so doc_info
    // carries the full font/border/charShape/paraShape/style tables
    // that the surgical writer keys off. Without this the importer's
    // doc_info only holds the synthesised heading slots, and the
    // header rewriter trims every charPr/paraPr beyond IR.len() — a
    // 333KB header.xml ships at ~64KB on round-trip.
    if let Some(header_bytes) = doc.unknown_streams.get("Contents/header.xml") {
        if let Ok(hdr) = crate::hwpx::header_xml::parse_header_xml(header_bytes) {
            doc.doc_info.font_faces = hdr.font_faces;
            doc.doc_info.border_fills = hdr.border_fills;
            doc.doc_info.char_shapes = hdr.char_shapes;
            doc.doc_info.para_shapes = hdr.para_shapes;
            doc.doc_info.styles = hdr.styles;
        }
    }
    if let Some(copies) = edit_colors {
        copies.add_to(&mut doc);
    }

    // Verify-gate: `SECTION_BYTES` freezes a section for byte-equal
    // replay, but the body records above it may have been edited after
    // export. Replaying the frozen bytes would silently discard those
    // edits. Compare the frozen XML's text against the typed
    // paragraphs' text (whitespace/object-marker insensitive); on
    // mismatch drop the verbatim cache so the writer rebuilds the
    // section from the edited paragraphs. HWP5 binary caches are left
    // alone — no cheap text diff exists for them.
    for section in &mut doc.sections {
        let Some(bytes) = section.stream_bytes.as_deref() else {
            continue;
        };
        if !crate::hwpx::writer::looks_like_xml(bytes) {
            continue;
        }
        let Ok(frozen) = crate::hwpx::section_xml::parse_section_xml(bytes) else {
            continue;
        };
        // Files from before EQUATION / TEXTBOX records existed show none
        // of either; that isn't an edit.
        let objects = objects_listed || crate::inline_objects::count(&section.paragraphs) > 0;
        let captions =
            captions_listed || crate::inline_objects::count_captions(&section.paragraphs) > 0;
        let text = |paragraphs: &[Paragraph]| {
            let text = comparable_text(paragraphs, objects, captions);
            if raw_glyphs {
                return text;
            }
            // Written when exports still turned boxed digits into ①②③.
            text.chars()
                .map(|c| crate::export::markdown::translate_pua_bullet(c).unwrap_or(c))
                .collect()
        };
        if text(&frozen.paragraphs) != text(&section.paragraphs) {
            let lines = crate::line_layout::collect(section);
            section.stream_bytes = None;
            // Salvage the original page geometry before discarding
            // the frozen bytes — the rebuilt section must keep the
            // source margins / gutter / header-footer heights, or
            // the changed body width re-wraps every line. (Also
            // rescues md files exported before `sec_pr=` carry.)
            if section.sec_pr_xml.is_none() {
                section.sec_pr_xml = frozen.sec_pr_xml.clone();
            }
            // Table-level layout props (frame fill, inner padding,
            // cell gap) from md files exported before those attrs
            // were carried. Positional zip in document order — text
            // edits don't add or remove tables, so a count match
            // means the mapping is sound; on mismatch skip rather
            // than misattribute.
            let mut frozen_tables = Vec::new();
            collect_tables(&frozen.paragraphs, &mut frozen_tables);
            let mut typed_count = Vec::new();
            collect_tables(&section.paragraphs, &mut typed_count);
            if frozen_tables.len() == typed_count.len() {
                let mut idx = 0usize;
                transplant_table_props(&mut section.paragraphs, &frozen_tables, &mut idx);
            }
            // Re-insert the source's empty paragraphs (blank lines —
            // vertical rhythm) and copy per-paragraph header bits
            // (forced page breaks, style ids) the md didn't carry.
            // Rescues md files exported before those records existed;
            // a no-op for current exports, which carry them inline.
            align_paragraphs(&frozen.paragraphs, &mut section.paragraphs);
            // Edited paragraphs go without lines, so Hancom lays them
            // out and moves what follows; the rest keep theirs.
            crate::line_layout::restore(&mut section.paragraphs, &lines, None);
        }
    }

    blank_missing_images(&mut doc);
    Ok(doc)
}

/// Without their images (`assets=none`) the pictures of a replayed
/// section become empty frames. Rebuilt sections get them when they
/// are written.
fn blank_missing_images(doc: &mut IrDocument) {
    let stems: HashSet<String> = doc
        .bin_data
        .iter()
        .map(|e| e.id.split_once('.').map_or(e.id.as_str(), |(stem, _)| stem).to_string())
        .collect();
    let blank = |bytes: &mut Vec<u8>| {
        let Ok(xml) = std::str::from_utf8(bytes) else { return };
        let known = |id: &str| stems.contains(id);
        if let Cow::Owned(out) = crate::hwpx::blank::blank_missing_images(xml, &known) {
            *bytes = out.into_bytes();
        }
    };
    for bytes in doc.sections.iter_mut().filter_map(|s| s.stream_bytes.as_mut()) {
        if crate::hwpx::writer::looks_like_xml(bytes) {
            blank(bytes);
        }
    }
    if let Some(bytes) = doc.unknown_streams.get_mut("Contents/header.xml") {
        blank(bytes);
    }
}

/// Pre-order (document order) walk collecting every table, nested
/// ones included, along with the paragraph that anchors it. Used by
/// the verify-gate to pair frozen tables with their typed
/// counterparts positionally.
fn collect_tables<'a>(
    paragraphs: &'a [Paragraph],
    out: &mut Vec<(&'a Paragraph, &'a TableControl)>,
) {
    for p in paragraphs {
        for c in &p.controls {
            if let ControlKind::Table(t) = &c.kind {
                out.push((p, t));
                for cell in &t.cells {
                    collect_tables(&cell.paragraphs, out);
                }
            }
        }
    }
}

/// Same pre-order walk on the mutable side, copying table-level
/// layout props from the positionally-matching frozen table wherever
/// the typed value is still the "not carried" default, and the
/// anchor paragraph's shape ids onto the typed wrapper — an inline
/// (treatAsChar) table's spacing comes from its anchor's paraShape,
/// so losing it to slot 0 changes the page's total height. Explicit
/// md attrs win — only defaults are filled in.
fn transplant_table_props(
    paragraphs: &mut [Paragraph],
    frozen: &[(&Paragraph, &TableControl)],
    idx: &mut usize,
) {
    for p in paragraphs {
        let mut frozen_anchor: Option<&Paragraph> = None;
        for c in &mut p.controls {
            if let ControlKind::Table(t) = &mut c.kind {
                if let Some((owner, src)) = frozen.get(*idx) {
                    *idx += 1;
                    frozen_anchor = Some(owner);
                    if t.border_fill_id == 0 {
                        t.border_fill_id = src.border_fill_id;
                    }
                    if t.padding == [0; 4] {
                        t.padding = src.padding;
                    }
                    if t.cell_spacing == 0 {
                        t.cell_spacing = src.cell_spacing;
                    }
                }
                for cell in &mut t.cells {
                    transplant_table_props(&mut cell.paragraphs, frozen, idx);
                }
            }
        }
        if let Some(owner) = frozen_anchor {
            // Shape bits only — page breaks are transplanted by the
            // text-anchored alignment, which self-corrects around
            // edits; the positional table zip can slip by one in
            // deeply nested regions and would misplace a break.
            copy_shape_bits(owner, p);
        }
    }
}

/// Blank paragraph: no controls and no visible text. These are the
/// blank lines that give a document its vertical rhythm; md exports
/// prior to 2026-07-02 dropped them entirely.
fn is_blank(p: &Paragraph) -> bool {
    p.controls.is_empty()
        && p
            .text
            .chars()
            .all(|c| c.is_whitespace() || c == '\u{FFFC}')
}

fn strip_visible(s: &str) -> String {
    s.chars()
        // Exports leave soft hyphens out.
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{FFFC}' | '\u{00AD}'))
        .collect()
}

/// Do a frozen and a typed paragraph carry the same visible text?
/// Old exports flattened `<hp:lineBreak/>` paragraphs to their first
/// line — accept that prefix as equal so those still anchor.
fn same_text(f: &Paragraph, t: &Paragraph) -> bool {
    let fs = strip_visible(&f.text);
    let ts = strip_visible(&t.text);
    if fs == ts {
        return true;
    }
    !ts.is_empty()
        && f.text.contains('\n')
        && strip_visible(f.text.split('\n').next().unwrap_or("")) == ts
}

/// Anchored alignment of frozen (source) paragraphs against typed
/// (md-imported) paragraphs. Pairs on matching visible text and
/// resyncs across local insertions/deletions with a bounded
/// lookahead, so an AI edit desyncs at most its own neighbourhood —
/// a purely positional walk used to smear page breaks and blank
/// lines onto the wrong paragraphs for the entire rest of the
/// document. Re-inserts blank paragraphs the md didn't carry and
/// copies per-paragraph header bits onto each pair; recurses into
/// paired tables cell-by-cell.
fn align_paragraphs(frozen: &[Paragraph], typed: &mut Vec<Paragraph>) {
    const WINDOW: usize = 5;
    let mut i = 0usize;
    let mut j = 0usize;
    while i < frozen.len() {
        let f = &frozen[i];
        if is_blank(f) {
            if typed.get(j).is_some_and(is_blank) {
                copy_header_bits(f, &mut typed[j]);
            } else {
                let mut clone = f.clone();
                // Layout cache is stale by definition here (the
                // section was edited); the gate wipes the rest.
                clone.line_segments.clear();
                typed.insert(j, clone);
            }
            i += 1;
            j += 1;
            continue;
        }
        if j >= typed.len() {
            break;
        }
        if same_text(f, &typed[j]) {
            pair_paragraphs(f, &mut typed[j]);
            i += 1;
            j += 1;
            continue;
        }
        // Mismatch — try to resync within a small window before
        // declaring this an in-place edit.
        let t_skip = (1..=WINDOW).find(|k| {
            typed
                .get(j + k)
                .is_some_and(|t| !is_blank(t) && same_text(f, t))
        });
        let f_skip = (1..=WINDOW).find(|k| {
            frozen
                .get(i + k)
                .is_some_and(|fk| !is_blank(fk) && same_text(fk, &typed[j]))
        });
        match (t_skip, f_skip) {
            // Typed inserted paragraphs (AI additions) — keep them,
            // don't scatter frozen blanks into the inserted run.
            (Some(tk), None) => j += tk,
            // Frozen paragraphs deleted/replaced by the edit.
            (None, Some(fk)) => i += fk,
            (Some(tk), Some(fk)) => {
                if tk <= fk {
                    j += tk;
                } else {
                    i += fk;
                }
            }
            // In-place edit — still the same paragraph slot.
            (None, None) => {
                pair_paragraphs(f, &mut typed[j]);
                i += 1;
                j += 1;
            }
        }
    }
}

/// Copy everything the md didn't carry from a frozen paragraph onto
/// its aligned typed counterpart.
fn pair_paragraphs(f: &Paragraph, t: &mut Paragraph) {
    copy_header_bits(f, t);
    // Restore text lost after `<hp:lineBreak/>` in older exports:
    // their md carried only the first line, so the tail never
    // reached the editing AI. Restore only when the typed text is
    // exactly the frozen text's first line (whitespace-insensitive)
    // — an edited prefix fails the match and the edit wins.
    if f.text.contains('\n') {
        let first_line = f.text.split('\n').next().unwrap_or("");
        if strip_visible(&t.text) == strip_visible(first_line) {
            t.text = f.text.clone();
            t.char_shape_runs = f.char_shape_runs.clone();
        }
    }
    align_tables(f, t);
}

fn copy_header_bits(f: &Paragraph, t: &mut Paragraph) {
    if f.header.page_break_before {
        t.header.page_break_before = true;
    }
    if f.header.column_break_before() {
        t.header.set_column_break_before(true);
    }
    copy_shape_bits(f, t);
}

fn copy_shape_bits(f: &Paragraph, t: &mut Paragraph) {
    if t.header.style_id == 0 {
        t.header.style_id = f.header.style_id;
    }
    // Slot 0 on the typed side means "not carried" (older md, or a
    // wrapper the importer synthesised) — restore the source shape.
    if t.header.para_shape_id == 0 && f.header.para_shape_id != 0 {
        t.header.para_shape_id = f.header.para_shape_id;
    }
    if t.char_shape_runs.is_empty() && !f.char_shape_runs.is_empty() {
        t.char_shape_runs = f.char_shape_runs.clone();
    }
}

/// Pair the tables of two aligned paragraphs in order and align each
/// pair's cells by (row, col).
fn align_tables(f: &Paragraph, t: &mut Paragraph) {
    let f_tables: Vec<&TableControl> = f
        .controls
        .iter()
        .filter_map(|c| match &c.kind {
            ControlKind::Table(ft) => Some(ft),
            _ => None,
        })
        .collect();
    let mut ti = 0usize;
    for c in &mut t.controls {
        if let ControlKind::Table(tt) = &mut c.kind {
            if let Some(ft) = f_tables.get(ti) {
                ti += 1;
                for cell in &mut tt.cells {
                    if let Some(fc) = ft
                        .cells
                        .iter()
                        .find(|c2| c2.row == cell.row && c2.col == cell.col)
                    {
                        align_paragraphs(&fc.paragraphs, &mut cell.paragraphs);
                        cell.para_count = cell.paragraphs.len() as i32;
                    }
                }
            }
        }
    }
}

/// Concatenated paragraph text (tables included, depth-first, and with
/// `objects` also equation scripts and text boxes, with `captions`
/// those of pictures) with whitespace and U+FFFC object markers stripped — the equality key
/// the verify-gate uses to decide whether the body records still
/// match a frozen `SECTION_BYTES` cache. Whitespace-only edits are
/// deliberately invisible to this key: false negatives there are
/// harmless next to losing byte-equal replay on every roundtrip.
fn comparable_text(paragraphs: &[Paragraph], objects: bool, captions: bool) -> String {
    fn walk(paragraphs: &[Paragraph], objects: bool, captions: bool, out: &mut String) {
        for p in paragraphs {
            out.push_str(&strip_visible(&p.text));
            // The records list these ahead of a paragraph's tables.
            for control in p.controls.iter().filter(|_| objects) {
                match &control.kind {
                    ControlKind::Equation(eq) => {
                        out.push('\u{1}');
                        out.push_str(&strip_visible(&eq.script));
                    }
                    ControlKind::TextBox(b) => {
                        for body in &b.bodies {
                            out.push('\u{2}');
                            walk(body, objects, captions, out);
                        }
                    }
                    _ => {}
                }
            }
            for control in &p.controls {
                match &control.kind {
                    ControlKind::Table(table) => {
                        for cell in &table.cells {
                            walk(&cell.paragraphs, objects, captions, out);
                        }
                    }
                    ControlKind::Picture(p) if captions && !p.caption.is_empty() => {
                        out.push('\u{3}');
                        walk(&p.caption, objects, captions, out);
                    }
                    _ => {}
                }
            }
        }
    }
    let mut out = String::new();
    walk(paragraphs, objects, captions, &mut out);
    out
}

/// What a paragraph's record says beyond its text and shape ids.
#[derive(Default)]
struct Extras {
    /// `page_break=1` — start this paragraph on a new page.
    page: bool,
    /// `column_break=1` — start it in the next column.
    column: bool,
    /// `col_def=` — the column layout from here on.
    columns: Option<Vec<u8>>,
    /// `style=` — index into the source's style table.
    style: Option<u8>,
    /// `ctrls=offset:key|…` — XML parts in the text, still as keys.
    xml: Vec<InlineXml>,
}

impl Extras {
    fn parse(attrs: &AttrMap, styled: bool) -> Self {
        let part = |piece: &str| {
            let mut fields = piece.split(':');
            let at = parse_offset(fields.next()?)?;
            let xml = fields.next()?.to_string();
            Some(InlineXml { at, xml, char_shape: fields.next().and_then(|s| s.parse().ok()) })
        };
        Self {
            page: attrs.get_int("page_break").unwrap_or(0) != 0,
            column: attrs.get_int("column_break").unwrap_or(0) != 0,
            columns: attrs.0.get("col_def").and_then(|v| crate::hwpx::columns::decode(v)),
            style: attrs.get_int("style").filter(|_| styled).and_then(|n| n.try_into().ok()),
            xml: attrs
                .0
                .get("ctrls")
                .map(|v| v.split('|').filter_map(part).collect())
                .unwrap_or_default(),
        }
    }

    fn apply(self, para: &mut Paragraph) {
        para.header.page_break_before = self.page;
        para.header.set_column_break_before(self.column);
        if let Some(style) = self.style {
            para.header.style_id = style;
        }
        para.inline_xml = self.xml;
        if let Some(data) = self.columns {
            para.controls.insert(0, crate::hwpx::columns::control(data));
        }
    }
}

/// The paragraph a table or picture lives in, as told by the record
/// before it.
struct Anchor {
    para_shape: u32,
    char_shape: u32,
    /// Empty when `char_shape` covers it.
    runs: Vec<CharShapeRun>,
    line_segments: Vec<LineSegment>,
    extras: Extras,
}

impl Anchor {
    /// In a cell the table's or picture's own record tells:
    /// `anchor=ps:cs`, `runs=`, `lineseg=` and the extras.
    fn parse(attrs: &AttrMap, styled: bool) -> Option<Self> {
        let (ps, cs) = attrs.0.get("anchor")?.split_once(':')?;
        Some(Self {
            para_shape: ps.trim().parse().ok()?,
            char_shape: cs.trim().parse().ok()?,
            runs: attrs.0.get("runs").map(|v| parse_runs(v)).unwrap_or_default(),
            line_segments: attrs
                .0
                .get("lineseg")
                .map(|v| crate::lineseg_codec::decode(v))
                .unwrap_or_default(),
            extras: Extras::parse(attrs, styled),
        })
    }

    fn apply(self, para: &mut Paragraph) {
        para.header.para_shape_id = self.para_shape as u16;
        if self.char_shape != 0 {
            para.char_shape_runs.push(CharShapeRun { start: 0, char_shape_id: self.char_shape });
        }
        set_runs(para, self.runs);
        para.line_segments = self.line_segments;
        self.extras.apply(para);
    }
}

enum State {
    Idle,
    /// `explicit_level` is `Some(N)` when the PARAGRAPH record
    /// carried `level=N`. The TEXT branch falls back to a `# `-
    /// prefix scan when this is `None`. `para_shape_id` /
    /// `char_shape_id` are the slot ids the PARAGRAPH record
    /// carries — applied to the resulting `Paragraph::header` /
    /// `char_shape_runs` so HWPX `paraPrIDRef` / `charPrIDRef`
    /// route to the matching shape entries on round-trip.
    ExpectingParagraphText {
        explicit_level: Option<u8>,
        para_shape_id: u32,
        char_shape_id: u32,
        /// Line layout from the PARAGRAPH record's `lineseg=` attr,
        /// applied to the paragraph so multi-line bodies keep their
        /// per-line geometry instead of collapsing to a single seed.
        line_segments: Vec<LineSegment>,
        extras: Extras,
        /// `runs=at:id|…` — character-shape runs when the paragraph
        /// uses more than one; empty means `char_shape_id` covers it.
        runs: Vec<CharShapeRun>,
    },
    /// Builder stack: `last()` is the innermost table. A `TABLE[`
    /// record while already in a table pushes a nested builder; its
    /// `END TABLE` pops it and attaches the finished table to the
    /// parent's current cell. A flat single-builder state here used
    /// to *finish* the outer table on nested `TABLE[` — flattening
    /// every nested form table into top-level siblings and dropping
    /// the outer table's remaining cells.
    InTable(Vec<LlmTableBuilder>),
}

/// Held between an `ASSET[…]` line and its following `DATA: …`
/// line so the data URI decode happens with the asset's id /
/// bin_id metadata in hand.
struct PendingAsset {
    /// Reserved for future use — `BinaryEntry.id` is currently the
    /// only field needed downstream, but keeping `bin_id` here means
    /// any later cross-validation (PictureControl.bin_id matching
    /// ASSET.bin_id) doesn't need a re-parse.
    #[allow(dead_code)]
    bin_id: Option<u16>,
    source_id: String,
}

#[derive(Default)]
struct LlmTableBuilder {
    rows: u16,
    cols: u16,
    cells: Vec<TableCell>,
    pending: Option<PendingCell>,
    /// Table-level `borderFillIDRef` from the `TABLE[border_fill=N]`
    /// attribute. 0 = no table-level border (cells provide their own).
    border_fill_id: u16,
    /// Inner cell padding `[left, right, top, bottom]` from
    /// `in_margin=l:r:t:b`; zeros mean "not carried" (writer falls
    /// back to the Hancom default).
    padding: [i16; 4],
    /// Cell gap from `cell_spacing=N`.
    cell_spacing: i16,
    /// HWP5 table attribute (`attr=`) and object placement
    /// (`layout=`); absent for HWPX-sourced tables.
    attribute: u32,
    layout: Option<hwp_transpiler_core::ir::body::ObjectLayout>,
    /// Anchor-paragraph properties consumed from the PARAGRAPH record
    /// immediately preceding this table's `TABLE[` record. Applied to
    /// the wrapper paragraph at END TABLE — the anchor's paraShape
    /// decides the spacing around an inline table.
    anchor: Option<Anchor>,
    /// `inline=1`: the table hangs in the paragraph before it.
    inline: bool,
    /// Set when this collects a TEXTBOX rather than a TABLE: the shape
    /// around the text. Each cell then holds one text body.
    shell: Option<Vec<String>>,
    /// Set when this collects a picture's caption.
    caption: bool,
    /// `no_adjust=1`, `lock=1` and `xml=` of a TABLE.
    no_adjust: bool,
    locked: bool,
    xml: String,
}

#[derive(Default)]
struct PendingCell {
    row: u16,
    col: u16,
    row_span: u16,
    col_span: u16,
    /// `border_fill` attribute from the CELL record. Falls back to 1
    /// (skeleton's plain SOLID 0.12mm) when the attr is missing —
    /// keeps GFM-imported tables visible while letting LLM-mode
    /// round-trip preserve the source's per-cell border style.
    border_fill_id: u16,
    /// Real cell geometry (HWPUNIT) from the CELL record. `0` when the
    /// attr is absent (older exports / GFM) → `apply_defaults` then
    /// distributes the page width evenly as before.
    width_hwpu: u32,
    height_hwpu: u32,
    text_width_hwpu: u32,
    property: u32,
    padding_hwpu: [u16; 4],
    name: Option<String>,
}

impl LlmTableBuilder {
    fn set_pending_text_with_shapes(
        &mut self,
        text: String,
        ps: u32,
        cs: u32,
        segs: Vec<LineSegment>,
    ) {
        if let Some(p) = self.pending.take() {
            self.push_cell(p, text, ps, cs, segs);
        } else if let Some(cell) = self.cells.last_mut() {
            // Second and later TEXT records of the same CELL block —
            // each is its own paragraph. These used to be silently
            // dropped, which deleted every multi-paragraph cell's
            // body past the first line.
            let mut para = Paragraph::default();
            para.text = text;
            para.line_segments = segs;
            para.header.para_shape_id = ps as u16;
            if cs != 0 {
                para.char_shape_runs.push(CharShapeRun {
                    start: 0,
                    char_shape_id: cs,
                });
            }
            cell.paragraphs.push(para);
            cell.para_count = cell.paragraphs.len() as i32;
        }
    }
    /// Append a pre-built paragraph (nested table / figure wrapper)
    /// to the current cell, materialising a pending CELL record if
    /// its first content is structural rather than text.
    fn attach_paragraph(&mut self, para: Paragraph) {
        if let Some(p) = self.pending.take() {
            self.push_cell_with_paragraph(p, para);
        } else if let Some(cell) = self.cells.last_mut() {
            cell.paragraphs.push(para);
            cell.para_count = cell.paragraphs.len() as i32;
        }
    }
    fn push_cell_with_paragraph(&mut self, p: PendingCell, para: Paragraph) {
        self.cells.push(TableCell {
            row: p.row,
            col: p.col,
            row_span: p.row_span,
            col_span: p.col_span,
            para_count: 1,
            border_fill_id: p.border_fill_id,
            width_hwpu: p.width_hwpu,
            height_hwpu: p.height_hwpu,
            text_width_hwpu: p.text_width_hwpu,
            property: p.property,
            padding_hwpu: p.padding_hwpu,
            name: p.name,
            paragraphs: vec![para],
            ..TableCell::default()
        });
        self.rows = self.rows.max(p.row + p.row_span);
        self.cols = self.cols.max(p.col + p.col_span);
    }
    /// Last paragraph of the current cell.
    fn last_paragraph(&mut self) -> &mut Paragraph {
        if self.cells.is_empty() && self.pending.is_none() {
            self.pending = Some(PendingCell::default());
        }
        self.flush_pending();
        last_or_new(&mut self.cells.last_mut().unwrap().paragraphs)
    }
    fn flush_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            self.push_cell(p, String::new(), 0, 0, Vec::new());
        }
    }
    fn push_cell(
        &mut self,
        p: PendingCell,
        text: String,
        ps: u32,
        cs: u32,
        segs: Vec<LineSegment>,
    ) {
        let mut para = Paragraph::default();
        para.text = text;
        para.line_segments = segs;
        para.header.para_shape_id = ps as u16;
        if cs != 0 {
            para.char_shape_runs.push(CharShapeRun {
                start: 0,
                char_shape_id: cs,
            });
        }
        self.cells.push(TableCell {
            row: p.row,
            col: p.col,
            row_span: p.row_span,
            col_span: p.col_span,
            para_count: 1,
            border_fill_id: p.border_fill_id,
            width_hwpu: p.width_hwpu,
            height_hwpu: p.height_hwpu,
            text_width_hwpu: p.text_width_hwpu,
            property: p.property,
            padding_hwpu: p.padding_hwpu,
            name: p.name,
            paragraphs: vec![para],
            ..TableCell::default()
        });
        self.rows = self.rows.max(p.row + p.row_span);
        self.cols = self.cols.max(p.col + p.col_span);
    }
    fn finish(mut self) -> TableControl {
        self.flush_pending();
        // Distribute the default A4 text-region width evenly across
        // columns so HWPX viewers don't collapse 0-width cells.
        // Heights default to a single text-row.
        // A placed table comes from a document: a height it doesn't
        // give is 0 there, which leaves it to the text.
        let unset: Vec<bool> = self.cells.iter().map(|c| c.height_hwpu == 0).collect();
        super::cell_sizes::apply_defaults(&mut self.cells, self.cols);
        if self.layout.is_some() {
            for (cell, _) in self.cells.iter_mut().zip(unset).filter(|(_, unset)| *unset) {
                cell.height_hwpu = 0;
            }
        }
        let row_cell_counts = vec![self.cols; self.rows as usize];
        TableControl {
            rows: self.rows,
            cols: self.cols,
            row_cell_counts,
            cells: self.cells,
            border_fill_id: self.border_fill_id,
            padding: self.padding,
            cell_spacing: self.cell_spacing,
            attribute: self.attribute,
            layout: self.layout,
            no_adjust: self.no_adjust,
            locked: self.locked,
            extra_xml: [self.xml, String::new(), String::new()],
            ..TableControl::default()
        }
    }
}

fn flush_state(state: &mut State, section: &mut Section) {
    match std::mem::replace(state, State::Idle) {
        State::Idle => {}
        State::ExpectingParagraphText {
            explicit_level,
            para_shape_id,
            char_shape_id,
            line_segments,
            extras,
            runs,
        } => {
            // PARAGRAPH record with no TEXT line — a deliberately
            // empty paragraph. Each is a real blank line in the
            // source document; materialise it so vertical spacing
            // (and where page breaks fall) survives the round-trip.
            let level = explicit_level.unwrap_or(0);
            let mut p = make_paragraph(
                level,
                String::new(),
                para_shape_id,
                char_shape_id,
                line_segments,
            );
            set_runs(&mut p, runs);
            extras.apply(&mut p);
            section.paragraphs.push(p);
        }
        State::InTable(mut stack) => {
            // Mid-table flush at section boundary — collapse the
            // builder stack innermost-first so nested cells aren't
            // lost, then land the outermost table in the section.
            while let Some(builder) = stack.pop() {
                close_builder(builder, stack.last_mut(), section);
            }
        }
    }
}

/// Land a finished table or text box in its container: in the paragraph
/// before it, or for a table not marked `inline` one of its own.
fn close_builder(
    mut builder: LlmTableBuilder,
    parent: Option<&mut LlmTableBuilder>,
    section: &mut Section,
) {
    if builder.caption {
        builder.flush_pending();
        let caption = builder.cells.into_iter().flat_map(|c| c.paragraphs).collect();
        if let Some(Control { kind: ControlKind::Picture(p), .. }) =
            owner_of(parent, section).controls.last_mut()
        {
            p.caption = caption;
        }
        return;
    }
    if let Some(shell) = builder.shell.take() {
        builder.flush_pending();
        let text_box = Control {
            kind: ControlKind::TextBox(TextBoxControl {
                shell,
                bodies: builder.cells.into_iter().map(|c| c.paragraphs).collect(),
            }),
            caption_text: None,
        };
        owner_of(parent, section).controls.push(text_box);
        return;
    }
    if builder.inline {
        let table = Control { kind: ControlKind::Table(builder.finish()), caption_text: None };
        owner_of(parent, section).controls.push(table);
        return;
    }
    let anchor = builder.anchor.take();
    let wrapper = table_wrapper(builder.finish(), anchor);
    match parent {
        Some(p) => p.attach_paragraph(wrapper),
        None => section.paragraphs.push(wrapper),
    }
}

fn owner_of<'a>(
    parent: Option<&'a mut LlmTableBuilder>,
    section: &'a mut Section,
) -> &'a mut Paragraph {
    match parent {
        Some(p) => p.last_paragraph(),
        None => last_or_new(&mut section.paragraphs),
    }
}

/// The paragraph an EQUATION, TEXTBOX or inline TABLE / FIGURE belongs
/// to: the one written last, finishing it first if it is still open.
fn last_paragraph<'a>(state: &'a mut State, section: &'a mut Section) -> &'a mut Paragraph {
    if matches!(state, State::ExpectingParagraphText { .. }) {
        flush_state(state, section);
    }
    if let State::InTable(stack) = state {
        if let Some(builder) = stack.last_mut() {
            return builder.last_paragraph();
        }
    }
    last_or_new(&mut section.paragraphs)
}

fn last_or_new(paragraphs: &mut Vec<Paragraph>) -> &mut Paragraph {
    if paragraphs.is_empty() {
        paragraphs.push(Paragraph::default());
    }
    paragraphs.last_mut().unwrap()
}

/// Build the anchor paragraph a finished table lives in, applying
/// any shape ids consumed from the PARAGRAPH record that preceded
/// the table.
fn table_wrapper(table: TableControl, anchor: Option<Anchor>) -> Paragraph {
    let mut wrapper = Paragraph::default();
    wrapper.text = "\u{FFFC}".into();
    wrapper.controls.push(Control {
        kind: ControlKind::Table(table),
        caption_text: None,
    });
    if let Some(anchor) = anchor {
        anchor.apply(&mut wrapper);
    }
    wrapper
}

/// Pull the comma-separated `key=value` attribute set out of a
/// `KIND[…]` record line. Tolerates whitespace and stops scanning at
/// the first `]`. Values can't contain `,` or `]` (matches the
/// exporter's emit guarantees).
fn parse_attrs(line: &str) -> AttrMap {
    let mut map = HashMap::new();
    let Some(open) = line.find('[') else {
        return AttrMap(map);
    };
    let rest = &line[open + 1..];
    let body = rest.split(']').next().unwrap_or("");
    for piece in body.split(',') {
        let piece = piece.trim();
        if let Some((k, v)) = piece.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    AttrMap(map)
}

struct AttrMap(HashMap<String, String>);

impl AttrMap {
    fn get_int(&self, key: &str) -> Option<i64> {
        self.0.get(key).and_then(|v| v.parse::<i64>().ok())
    }
}

/// Build a body paragraph (`level=0`) or a heading paragraph
/// (`level=1..=6`). Heading paragraphs reference the matching
/// `style_id` / `para_shape_id` / `char_shape_id` so HWPX viewers
/// render with the heading style/font from the synthesised
/// DocInfo table.
fn make_paragraph(
    level: u8,
    text: String,
    para_shape: u32,
    char_shape: u32,
    line_segments: Vec<LineSegment>,
) -> Paragraph {
    let mut p = Paragraph::default();
    p.text = text;
    p.line_segments = line_segments;
    // PARAGRAPH record's `para_shape` overrides the heading-level
    // fallback when present. Heading paragraphs from `# `-prefix MD
    // (no doc_info) keep using `level` as the slot id since
    // `style_synth` synthesises one paraShape per heading level.
    let para_shape_id = if para_shape != 0 {
        para_shape as u16
    } else {
        level as u16
    };
    p.header = ParagraphHeader {
        style_id: level,
        para_shape_id,
        ..ParagraphHeader::default()
    };
    let char_shape_id = if char_shape != 0 {
        char_shape
    } else if level > 0 {
        level as u32
    } else {
        0
    };
    if char_shape_id != 0 || level > 0 {
        p.char_shape_runs.push(CharShapeRun {
            start: 0,
            char_shape_id,
        });
    }
    p
}

/// Decide the heading level for a TEXT line. Explicit `level=N`
/// from the PARAGRAPH record wins; otherwise check for a Markdown
/// `# ` … `###### ` prefix on the text and strip it. Returns the
/// `(level, body)` pair after any prefix removal.
fn resolve_heading(explicit: Option<u8>, text: &str) -> (u8, String) {
    if let Some(level) = explicit {
        return (level, text.to_string());
    }
    if let Some((level, rest)) = strip_atx_heading_prefix(text) {
        return (level, rest.to_string());
    }
    (0, text.to_string())
}

/// `"## Foo"` → `Some((2, "Foo"))`. Returns `None` when the line
/// isn't an ATX heading.
fn strip_atx_heading_prefix(text: &str) -> Option<(u8, &str)> {
    let mut hash_count = 0u8;
    for c in text.chars() {
        if c == '#' {
            hash_count += 1;
            if hash_count > 6 {
                return None;
            }
        } else {
            break;
        }
    }
    if hash_count == 0 {
        return None;
    }
    let after_hashes = &text[hash_count as usize..];
    let body = after_hashes.strip_prefix(' ')?;
    Some((hash_count, body))
}

/// Strip `TEXT: ` or `TEXT[…]: ` prefix; returns `None` for non-TEXT
/// lines.
fn strip_text_prefix(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("TEXT: ") {
        return Some(rest);
    }
    // Empty-body records: the caller trims trailing whitespace off
    // the raw line, so `TEXT: ` / `TEXT[…]: ` arrive as `TEXT:` /
    // `TEXT[…]:`. They mark deliberately empty paragraphs (blank
    // lines that give tall form cells their height) — return the
    // empty string rather than rejecting the record.
    if line == "TEXT:" {
        return Some("");
    }
    let rest = line.strip_prefix("TEXT[")?;
    if let Some(close) = rest.find("]: ") {
        return Some(&rest[close + 3..]);
    }
    if rest.ends_with("]:") {
        return Some("");
    }
    None
}

/// Inverse of `export::markdown_llm::escape_text` — restore `\n`
/// (Shift+Enter line breaks, `<hp:lineBreak/>`), `\t`, and literal
/// backslashes in TEXT record bodies.
pub(crate) fn unescape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('s') => out.push(' '),
            Some('u') if chars.as_str().starts_with('{') => {
                let code = chars.as_str()[1..].split('}').next().unwrap_or("");
                match u32::from_str_radix(code, 16).ok().and_then(char::from_u32) {
                    Some(c) => {
                        out.push(c);
                        chars = chars.as_str()[code.len() + 1..].chars();
                        chars.next();
                    }
                    None => out.push_str("\\u"),
                }
            }
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A `TEXT: …` or `TEXT[par-PATH,para_shape=N,char_shape=N,…]: …` line.
/// Attributes a bare or older line doesn't have are 0 or empty.
struct TextRecord<'a> {
    body: &'a str,
    para_shape: u32,
    char_shape: u32,
    line_segments: Vec<LineSegment>,
    runs: Vec<CharShapeRun>,
    extras: Extras,
}

/// `None` for lines that are no TEXT record.
fn parse_text_line(line: &str, styled: bool) -> Option<TextRecord<'_>> {
    let body = strip_text_prefix(line)?;
    let bare = !line.starts_with("TEXT[");
    let attrs = if bare { AttrMap(HashMap::new()) } else { parse_attrs(line) };
    let id = |name: &str| attrs.get_int(name).and_then(|n| n.try_into().ok()).unwrap_or(0);
    Some(TextRecord {
        body,
        para_shape: id("para_shape"),
        char_shape: id("char_shape"),
        line_segments: attrs
            .0
            .get("lineseg")
            .map(|v| crate::lineseg_codec::decode(v))
            .unwrap_or_default(),
        runs: attrs.0.get("runs").map(|v| parse_runs(v)).unwrap_or_default(),
        extras: Extras::parse(&attrs, styled),
    })
}

/// A UTF-16 offset into the text, or `$` for its end.
fn parse_offset(v: &str) -> Option<u32> {
    if v == "$" { Some(u32::MAX) } else { v.trim().parse().ok() }
}

/// Give the paragraph the runs its record names, if any.
fn set_runs(para: &mut Paragraph, runs: Vec<CharShapeRun>) {
    if runs.is_empty() {
        return;
    }
    let end = para.text.encode_utf16().count() as u32;
    para.char_shape_runs = runs;
    for r in &mut para.char_shape_runs {
        r.start = r.start.min(end);
    }
}

/// Decode `runs=0:33|5:7|$:9` (UTF-16 offset : charShape id). Malformed
/// entries are skipped; starts are kept ascending.
fn parse_runs(v: &str) -> Vec<CharShapeRun> {
    let mut runs: Vec<CharShapeRun> = Vec::new();
    for part in v.split('|') {
        let Some((at, id)) = part.split_once(':') else { continue };
        let (Some(start), Ok(char_shape_id)) = (parse_offset(at), id.trim().parse::<u32>())
        else {
            continue;
        };
        if runs.last().is_some_and(|r| r.start > start) {
            continue;
        }
        runs.push(CharShapeRun { start, char_shape_id });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_llm_format_by_leading_sigil() {
        assert!(looks_like_llm_format("SECTION[id=sec-0]\n"));
        assert!(looks_like_llm_format("\n\nSECTION[id=sec-0]\n"));
        assert!(!looks_like_llm_format("# Heading\n"));
        assert!(!looks_like_llm_format("Hello body."));
        assert!(!looks_like_llm_format(""));
    }

    #[test]
    fn empty_section_yields_one_empty_section() {
        let doc = from_llm_markdown("SECTION[id=sec-0]\n").expect("parse");
        assert_eq!(doc.sections.len(), 1);
        assert!(doc.sections[0].paragraphs.is_empty());
    }

    #[test]
    fn paragraph_text_collected() {
        let src = "SECTION[id=sec-0]\n\nPARAGRAPH[id=par-s0-p0]\nTEXT: 안녕\n";
        let doc = from_llm_markdown(src).expect("parse");
        assert_eq!(doc.sections[0].paragraphs.len(), 1);
        assert_eq!(doc.sections[0].paragraphs[0].text, "안녕");
    }

    #[test]
    fn simple_2x2_table_lands_with_correct_dims() {
        let src = "\
SECTION[id=sec-0]

TABLE[id=t,rows=2,cols=2]
CELL[id=c00,row=0,col=0,rowspan=1,colspan=1]
TEXT[c00-p0]: A
CELL[id=c01,row=0,col=1,rowspan=1,colspan=1]
TEXT[c01-p0]: B
CELL[id=c10,row=1,col=0,rowspan=1,colspan=1]
TEXT[c10-p0]: 1
CELL[id=c11,row=1,col=1,rowspan=1,colspan=1]
TEXT[c11-p0]: 2
END TABLE[t]
";
        let doc = from_llm_markdown(src).expect("parse");
        let table = match &doc.sections[0].paragraphs[0].controls[0].kind {
            ControlKind::Table(t) => t,
            _ => panic!("expected table"),
        };
        assert_eq!(table.rows, 2);
        assert_eq!(table.cols, 2);
        assert_eq!(table.cells.len(), 4);
    }

    #[test]
    fn cell_rowspan_and_colspan_extend_table_dims() {
        let src = "\
SECTION[id=sec-0]

TABLE[id=t,rows=2,cols=3]
CELL[id=c,row=0,col=0,rowspan=2,colspan=3]
TEXT[c-p0]: merged
END TABLE[t]
";
        let doc = from_llm_markdown(src).expect("parse");
        let table = match &doc.sections[0].paragraphs[0].controls[0].kind {
            ControlKind::Table(t) => t,
            _ => panic!(),
        };
        assert_eq!(table.rows, 2);
        assert_eq!(table.cols, 3);
        assert_eq!(table.cells[0].row_span, 2);
        assert_eq!(table.cells[0].col_span, 3);
        assert_eq!(table.cells[0].paragraphs[0].text, "merged");
    }

    #[test]
    fn paragraph_then_table_then_paragraph_preserves_order() {
        let src = "\
SECTION[id=sec-0]

PARAGRAPH[id=p0]
TEXT: 첫 단락

TABLE[id=t,rows=1,cols=1]
CELL[id=c,row=0,col=0,rowspan=1,colspan=1]
TEXT[c-p0]: 셀
END TABLE[t]

PARAGRAPH[id=p1]
TEXT: 마지막 단락
";
        let doc = from_llm_markdown(src).expect("parse");
        let ps = &doc.sections[0].paragraphs;
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[0].text, "첫 단락");
        assert_eq!(ps[1].text, "\u{FFFC}");
        assert!(matches!(ps[1].controls[0].kind, ControlKind::Table(_)));
        assert_eq!(ps[2].text, "마지막 단락");
    }

    #[test]
    fn parse_attrs_handles_whitespace_and_extra_keys() {
        let attrs = parse_attrs("CELL[ row = 3, col=4, rowspan = 2, colspan=5, role=header ]");
        assert_eq!(attrs.get_int("row"), Some(3));
        assert_eq!(attrs.get_int("col"), Some(4));
        assert_eq!(attrs.get_int("rowspan"), Some(2));
        assert_eq!(attrs.get_int("colspan"), Some(5));
        assert_eq!(attrs.0.get("role").map(String::as_str), Some("header"));
    }

    #[test]
    fn strip_text_prefix_handles_both_forms() {
        assert_eq!(strip_text_prefix("TEXT: hello"), Some("hello"));
        assert_eq!(strip_text_prefix("TEXT[some-id]: hello"), Some("hello"));
        assert_eq!(strip_text_prefix("not text"), None);
    }
}
