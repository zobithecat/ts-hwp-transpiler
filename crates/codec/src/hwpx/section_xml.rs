//! HWPX `Contents/section{N}.xml` → IR [`Section`] converter.
//!
//! Recursive-descent over `quick-xml` events. Each parser consumes
//! from the current open tag up to its matching close, building up
//! the IR structure as it goes. Unrecognised elements are skipped
//! (with `skip_until_close`) rather than erroring — HWPX has a wide
//! tag set (headers, footers, tracked-change markers, footnotes,
//! shapes, ...) that a minimum-viable reader doesn't need to support.
//!
//! Scope for v1:
//!   * `<hs:sec>` → `Section`
//!   * `<hp:secPr>` + `<hp:pagePr>` + `<hp:margin>` → `SectionProperties`
//!   * `<hp:p>` → `Paragraph` (text only, no CharShape runs)
//!   * `<hp:run>` → text accumulation + nested `<hp:tbl>` / `<hp:t>`
//!     / `<hp:lineBreak>`
//!   * `<hp:tbl rowCnt colCnt>` + `<hp:tr>` + `<hp:tc>` +
//!     `<hp:cellAddr>` + `<hp:cellSpan>` + `<hp:cellSz>` +
//!     `<hp:subList>` → `TableControl` + `TableCell`
//!
//! Kept as XML, untyped (`Paragraph::inline_xml`): fields, automatic
//! numbers, notes, headers and footers, shapes without text.
//!
//! Out of scope: line-segment arrays, tracked-change markers.
//!
//! These can be added incrementally without reshaping the parser —
//! just intercept the relevant `<hp:xxx>` Start event and decode.

use std::io::BufRead;

use hwp_transpiler_core::ir::{
    LineSegment,
    body::ObjectLayout, CharShapeRun, Control, ControlKind, EquationControl, InlineXml, IrError, Paragraph,
    PictureControl, Section, SectionProperties, TableCell, TableControl, TextBoxControl,
};
use quick_xml::events::{BytesEnd, BytesStart, Event};
use quick_xml::{Reader, Writer};

/// Entry point. Parses the entire section XML and returns a populated
/// `Section`. Page dimensions land in `section.properties` if the XML
/// carries a `<hp:pagePr>` block (HWPX always does).
/// Extract the verbatim section prolog from a section XML document:
/// the `<hp:secPr …>…</hp:secPr>` element (or its self-closing form)
/// plus the immediately-following `<hp:ctrl><hp:colPr …/></hp:ctrl>`
/// column definition when present. Hancom emits both back-to-back in
/// the first paragraph's first run; losing the colPr changes the
/// column width Hancom lays text into, which re-wraps every line and
/// pushes full-width tables past the right margin. Plain byte scan —
/// Hancom emits exactly one secPr per section and never nests it, so
/// the first open/close pair is the whole element. Returns `None`
/// when the input isn't UTF-8 or carries no secPr.
pub fn extract_sec_pr_fragment(xml: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(xml).ok()?;
    let start = text.find("<hp:secPr")?;
    // Self-closing? Find whichever terminator comes first after the
    // element name: `/>` before any `>` means an empty element.
    let after = &text[start..];
    let gt = after.find('>')?;
    let sec_pr_end = if after[..gt].ends_with('/') {
        gt + 1
    } else {
        after.find("</hp:secPr>")? + "</hp:secPr>".len()
    };
    let mut end = sec_pr_end;
    let rest = &after[sec_pr_end..];
    if rest.starts_with("<hp:ctrl><hp:colPr") {
        if let Some(ctrl_close) = rest.find("</hp:ctrl>") {
            end = sec_pr_end + ctrl_close + "</hp:ctrl>".len();
        }
    }
    Some(after[..end].to_string())
}

/// Without the lines: they are only good for the paragraphs as they
/// are here, and the writer trusts what it finds.
pub fn parse_section_xml(xml: &[u8]) -> Result<Section, IrError> {
    let mut section = parse_section_with_lines(xml)?;
    crate::inline_objects::walk_mut(&mut section.paragraphs, &mut |p| p.line_segments.clear());
    Ok(section)
}

/// With `line_segments` filled from `<hp:linesegarray>`.
pub(crate) fn parse_section_with_lines(xml: &[u8]) -> Result<Section, IrError> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);

    let mut section = Section::default();
    section.sec_pr_xml = extract_sec_pr_fragment(xml);
    let mut buf = Vec::new();

    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("section", e))?
        {
            Event::Start(e) => match local_name(&e) {
                "sec" => continue,
                "p" => {
                    let para = parse_paragraph(&mut reader, &e, &mut section.properties)?;
                    section.paragraphs.push(para);
                }
                _ => skip_until_close(&mut reader, e.name().as_ref())?,
            },
            Event::Empty(_) => {}
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    // The opening column definition already travels in `sec_pr_xml`.
    if section.sec_pr_xml.as_deref().is_some_and(|x| x.contains("<hp:colPr")) {
        if let Some(first) = section.paragraphs.first_mut() {
            if let Some(i) = first.controls.iter().position(|c| super::columns::definition(c).is_some()) {
                first.controls.remove(i);
            }
        }
    }
    Ok(section)
}

/// Parse one `<hp:p>` element up to its `</hp:p>`. Collects text from
/// each `<hp:run>` into `Paragraph.text`. A `<hp:secPr>` nested
/// anywhere inside (HWPX convention places it in the first
/// paragraph's first run) promotes its page dimensions into the
/// section's properties — we only write when the field is still zero
/// so earlier paragraphs can't be overridden by later ones.
fn parse_paragraph<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
    section_props: &mut SectionProperties,
) -> Result<Paragraph, IrError> {
    let mut para = Paragraph::default();
    // Wire paraPrIDRef into `para.header.para_shape_id` so the
    // render path can look up ParaShape.align() for text-align CSS.
    para.header.para_shape_id = u32_attr(start, "paraPrIDRef").unwrap_or(0) as u16;
    // Wire styleIDRef into `para.header.style_id` so the human /
    // LLM Markdown exporters' `heading_level` lookup (which keys
    // off `Style::name`) can re-classify headings on round-trip.
    // ParagraphHeader::style_id is a u8 — clamp anything past that.
    para.header.style_id = u32_attr(start, "styleIDRef").unwrap_or(0).min(255) as u8;
    // Forced page break — the doc's form pages (붙임/첨부) all start
    // with one; dropping it lets them flow onto the previous page.
    para.header.page_break_before = u32_attr(start, "pageBreak").unwrap_or(0) != 0;
    para.header.set_column_break_before(u32_attr(start, "columnBreak").unwrap_or(0) != 0);
    let mut buf = Vec::new();

    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("paragraph", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "p" => break,
            Event::Start(e) => match local_name(&e) {
                "run" => {
                    let char_pr_id = u32_attr(&e, "charPrIDRef");
                    parse_run(reader, &mut para, section_props, char_pr_id)?;
                }
                "linesegarray" => para.line_segments = parse_lines(reader)?,
                "secPr" => {
                    let props = parse_sec_pr(reader)?;
                    if section_props.page_width_hwpu == 0 {
                        *section_props = props;
                    }
                }
                _ => skip_until_close(reader, e.name().as_ref())?,
            },
            // `<hp:run charPrIDRef="35"/>` — a run with no content.
            // On an empty paragraph it is the only thing that says
            // which font (so which line height) the blank line has.
            Event::Empty(e) if local_name(&e) == "run" => {
                let shape_id = u32_attr(&e, "charPrIDRef").unwrap_or(0);
                if para.char_shape_runs.last().map(|r| r.char_shape_id) != Some(shape_id) {
                    para.char_shape_runs.push(CharShapeRun {
                        start: utf16_len(&para.text),
                        char_shape_id: shape_id,
                    });
                }
            }
            Event::Empty(_) | Event::Text(_) | Event::CData(_) => {}
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:p>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(para)
}

fn parse_lines<R: BufRead>(reader: &mut Reader<R>) -> Result<Vec<LineSegment>, IrError> {
    let mut lines = Vec::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf).map_err(|e| xml_err("linesegarray", e))? {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "linesegarray" => break,
            Event::Start(e) | Event::Empty(e) if local_name(&e) == "lineseg" => {
                let num = |name: &str| {
                    string_attr(&e, name).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0)
                };
                lines.push(LineSegment {
                    text_start: num("textpos") as u32,
                    vertical_position_hwpu: num("vertpos") as i32,
                    line_height_hwpu: num("vertsize") as i32,
                    text_height_hwpu: num("textheight") as i32,
                    baseline_distance_hwpu: num("baseline") as i32,
                    line_spacing_hwpu: num("spacing") as i32,
                    start_x_hwpu: num("horzpos") as i32,
                    width_hwpu: num("horzsize") as i32,
                    tag: num("flags") as u32,
                });
            }
            Event::Eof => return Err(IrError::Invalid("unexpected EOF inside <hp:linesegarray>".into())),
            _ => {}
        }
        buf.clear();
    }
    Ok(lines)
}

/// Consume a `<hp:run>` body. Each nested `<hp:t>` appends its text
/// to the enclosing paragraph; `<hp:lineBreak/>` becomes a `\n`;
/// `<hp:tbl>` becomes a `ControlKind::Table` on `para.controls`.
/// Any other tag is skipped.
fn parse_run<R: BufRead>(
    reader: &mut Reader<R>,
    para: &mut Paragraph,
    section_props: &mut SectionProperties,
    char_pr_id: Option<u32>,
) -> Result<(), IrError> {
    // Every HWPX run declares a `charPrIDRef` pointing into
    // `doc_info.char_shapes`. Open a shape run at the current UTF-16
    // offset so downstream exporters (MD bold/italic/strike + role
    // classifier's first-shape fingerprint) can resolve it. Runs with
    // no attribute default to id 0 so the exporter still sees
    // *something* rather than an empty `char_shape_runs`.
    let start_u16 = utf16_len(&para.text);
    let shape_id = char_pr_id.unwrap_or(0);
    // Collapse adjacent runs sharing the same shape to avoid boundary
    // noise in paragraphs with many runs of identical styling.
    let last_same = para
        .char_shape_runs
        .last()
        .map(|r| r.char_shape_id == shape_id)
        .unwrap_or(false);
    if !last_same {
        para.char_shape_runs.push(CharShapeRun {
            start: start_u16,
            char_shape_id: shape_id,
        });
    }

    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("run", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "run" => break,
            Event::Start(e) => match local_name(&e) {
                "t" => {
                    let base = utf16_len(&para.text);
                    let mut inside = Vec::new();
                    let text = read_text_content(reader, b"t", &mut inside)?;
                    para.text.push_str(&text);
                    para.inline_xml.extend(inside.into_iter().map(|(at, xml)| InlineXml {
                        at: base + at,
                        xml,
                        char_shape: Some(shape_id),
                    }));
                }
                "tbl" => {
                    let table = parse_table(reader, &e)?;
                    para.text.push(crate::inline_objects::MARK);
                    para.controls.push(Control {
                        kind: ControlKind::Table(table),
                        caption_text: None,
                    });
                }
                "pic" => {
                    let picture = parse_picture(reader, &e)?;
                    para.text.push(crate::inline_objects::MARK);
                    para.controls.push(Control {
                        caption_text: crate::inline_objects::caption_text(&picture.caption),
                        kind: ControlKind::Picture(picture),
                    });
                }
                // Like a table, these two leave a mark in the text
                // saying where in the paragraph they are anchored.
                "equation" => {
                    let equation = parse_equation(reader, &e)?;
                    para.text.push(crate::inline_objects::MARK);
                    para.controls.push(Control {
                        kind: ControlKind::Equation(equation),
                        caption_text: None,
                    });
                }
                "rect" | "ellipse" | "arc" | "polygon" | "curve" | "line" | "connectLine"
                | "container" => {
                    let (shell, bodies) = parse_shell(reader, &e)?;
                    if bodies.is_empty() {
                        push_xml(para, shell.concat(), shape_id);
                    } else {
                        para.text.push(crate::inline_objects::MARK);
                        para.controls.push(Control {
                            kind: ControlKind::TextBox(TextBoxControl { shell, bodies }),
                            caption_text: None,
                        });
                    }
                }
                "secPr" => {
                    let props = parse_sec_pr(reader)?;
                    if section_props.page_width_hwpu == 0 {
                        *section_props = props;
                    }
                }
                "ctrl" => {
                    let xml = element_xml(reader, &e)?;
                    match columns_in(&xml)? {
                        Some(columns) => para.controls.push(super::columns::control(columns)),
                        None => push_xml(para, xml, shape_id),
                    }
                }
                _ => {
                    let xml = element_xml(reader, &e)?;
                    push_xml(para, xml, shape_id);
                }
            },
            Event::Empty(e) => match local_name(&e) {
                "lineBreak" => para.text.push('\n'),
                "t" | "ctrl" | "secPr" => {}
                _ => {
                    let mut xml = Writer::new(Vec::new());
                    write_xml(&mut xml, Event::Empty(e))?;
                    push_xml(para, take_xml(&mut xml)?, shape_id);
                }
            },
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:run>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// Keep an element without a typed form at the current end of the text.
fn push_xml(para: &mut Paragraph, xml: String, char_shape: u32) {
    let at = utf16_len(&para.text);
    para.inline_xml.push(InlineXml { at, xml, char_shape: Some(char_shape) });
}

fn write_xml(w: &mut Writer<Vec<u8>>, e: Event) -> Result<(), IrError> {
    w.write_event(e).map_err(|e| IrError::Invalid(format!("hwpx xml (copy): {e}")))
}

fn take_xml(w: &mut Writer<Vec<u8>>) -> Result<String, IrError> {
    String::from_utf8(std::mem::take(w.get_mut()))
        .map_err(|e| IrError::Invalid(format!("hwpx xml (copy): {e}")))
}

/// The element `start` opens, up to and with its close, as written.
fn element_xml<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
) -> Result<String, IrError> {
    let mut xml = Writer::new(Vec::new());
    write_xml(&mut xml, Event::Start(start.borrow()))?;
    let mut depth = 1;
    let mut buf = Vec::new();
    while depth > 0 {
        let event = reader.read_event_into(&mut buf).map_err(|e| xml_err("copy", e))?;
        match &event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            Event::Eof => {
                return Err(IrError::Invalid("unexpected EOF inside an element".into()));
            }
            _ => {}
        }
        write_xml(&mut xml, event)?;
        buf.clear();
    }
    take_xml(&mut xml)
}

/// The column definition in an `<hp:ctrl>`, if that is what it holds.
fn columns_in(ctrl: &str) -> Result<Option<Vec<u8>>, IrError> {
    let mut columns: Option<super::columns::ColPr> = None;
    if ctrl.contains("colPr") {
        let mut reader = Reader::from_str(ctrl);
        loop {
            match reader.read_event().map_err(|e| xml_err("ctrl", e))? {
                Event::Start(e) | Event::Empty(e) => read_columns(&e, &mut columns),
                Event::Eof => break,
                _ => {}
            }
        }
    }
    Ok(columns.map(|c| c.to_hwp5()))
}

fn read_columns(e: &BytesStart, columns: &mut Option<super::columns::ColPr>) {
    let text = |name: &str| string_attr(e, name).unwrap_or_default();
    let number = |name: &str| u32_attr(e, name).unwrap_or(0);
    match (local_name(e), columns) {
        ("colPr", columns) => {
            *columns = Some(super::columns::ColPr {
                kind: text("type"),
                layout: text("layout"),
                count: number("colCount"),
                same_size: number("sameSz") != 0,
                gap: number("sameGap"),
                ..Default::default()
            })
        }
        ("colLine", Some(c)) => c.line = Some((text("type"), text("width"), text("color"))),
        ("colSz", Some(c)) => c.sizes.push((number("width"), number("gap"))),
        _ => {}
    }
}

/// Object header attributes every placed element shares.
fn object_layout(start: &BytesStart) -> ObjectLayout {
    ObjectLayout {
        z_order: i32_attr(start, "zOrder").unwrap_or(0),
        attribute: index_of(start, "textWrap", &["SQUARE", "TOP_AND_BOTTOM", "BEHIND_TEXT", "IN_FRONT_OF_TEXT"]) << 21
            | index_of(start, "textFlow", &["BOTH_SIDES", "LEFT_ONLY", "RIGHT_ONLY", "LARGEST_ONLY"]) << 24,
        ..Default::default()
    }
}

/// Fold an `<hp:sz>` / `<hp:pos>` / `<hp:outMargin>` child into the
/// layout. Any other element is ignored.
fn read_placement(e: &BytesStart, layout: &mut ObjectLayout) {
    match local_name(e) {
        "sz" => {
            layout.width = u32_attr(e, "width").unwrap_or(0);
            layout.height = u32_attr(e, "height").unwrap_or(0);
        }
        "pos" => {
            let bit = |name: &str, at: u32| (u32_attr(e, name).unwrap_or(0) & 1) << at;
            layout.attribute |= bit("treatAsChar", 0)
                | bit("affectLSpacing", 2)
                | bit("flowWithText", 13)
                | bit("allowOverlap", 14)
                | index_of(e, "vertRelTo", &["PAPER", "PAGE", "PARA"]) << 3
                | index_of(e, "vertAlign", &["TOP", "CENTER", "BOTTOM", "INSIDE", "OUTSIDE"]) << 5
                | index_of(e, "horzRelTo", &["PAPER", "PAGE", "COLUMN", "PARA"]) << 8
                | index_of(e, "horzAlign", &["LEFT", "CENTER", "RIGHT", "INSIDE", "OUTSIDE"]) << 10;
            layout.vert_offset = i32_attr(e, "vertOffset").unwrap_or(0);
            layout.horz_offset = i32_attr(e, "horzOffset").unwrap_or(0);
        }
        "outMargin" => {
            layout.out_margin = [
                u32_attr(e, "left").unwrap_or(0) as u16,
                u32_attr(e, "right").unwrap_or(0) as u16,
                u32_attr(e, "top").unwrap_or(0) as u16,
                u32_attr(e, "bottom").unwrap_or(0) as u16,
            ];
        }
        _ => {}
    }
}

/// Parse one `<hp:equation>` up to its close.
fn parse_equation<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
) -> Result<EquationControl, IrError> {
    let text = |name: &str| {
        start
            .attributes()
            .flatten()
            .find(|a| a.key.as_ref() == name.as_bytes())
            .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
            .filter(|v| !v.is_empty())
    };
    let color = text("textColor")
        .and_then(|v| u32::from_str_radix(v.strip_prefix('#')?, 16).ok())
        .map_or(0, |rgb| (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16 & 0xFF);
    let mut eq = EquationControl {
        font: text("font"),
        size_hwpu: i32_attr(start, "baseUnit").unwrap_or(0),
        baseline: i32_attr(start, "baseLine").unwrap_or(0),
        version: text("version"),
        line_mode: text("lineMode").as_deref() == Some("LINE"),
        color,
        ..EquationControl::default()
    };
    let mut layout = object_layout(start);
    let mut has_pos = false;
    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("equation", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "equation" => break,
            Event::Start(e) if local_name(&e) == "script" => {
                eq.script = read_text_content(reader, b"script", &mut Vec::new())?;
            }
            Event::Start(e) => skip_until_close(reader, e.name().as_ref())?,
            Event::Empty(e) => {
                has_pos |= local_name(&e) == "pos";
                read_placement(&e, &mut layout);
            }
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:equation>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    eq.layout = has_pos.then_some(layout);
    Ok(eq)
}

/// Read a shape or picture. Its paragraphs (every `<hp:subList>`, so a
/// caption's too) are parsed; the XML around them is copied as is, one
/// piece more than there are paragraph lists.
fn parse_shell<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
) -> Result<(Vec<String>, Vec<Vec<Paragraph>>), IrError> {
    let (mut shell, mut bodies) = (Vec::new(), Vec::new());
    let mut part = Writer::new(Vec::new());
    write_xml(&mut part, Event::Start(start.borrow()))?;
    let mut depth = 1;
    let mut buf = Vec::new();
    while depth > 0 {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("shape", e))?;
        match &event {
            Event::Start(e) if local_name(e) == "subList" => {
                let close = BytesEnd::new(String::from_utf8_lossy(e.name().as_ref()).into_owned());
                write_xml(&mut part, event.borrow())?;
                shell.push(take_xml(&mut part)?);
                bodies.push(parse_sub_list(reader)?);
                write_xml(&mut part, Event::End(close))?;
                buf.clear();
                continue;
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            Event::Eof => {
                return Err(IrError::Invalid("unexpected EOF inside a shape".into()));
            }
            _ => {}
        }
        write_xml(&mut part, event)?;
        buf.clear();
    }
    shell.push(take_xml(&mut part)?);
    Ok((shell, bodies))
}

/// Parse one `<hp:pic>` element. The whole element stays in the shell,
/// with the caption's paragraphs taken out.
fn parse_picture<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
) -> Result<PictureControl, IrError> {
    let (mut shell, bodies) = parse_shell(reader, start)?;
    if shell.len() > 2 {
        shell.drain(1..shell.len() - 1);
    }
    let (bin_id, width_hwpu, height_hwpu) = picture_basics(&shell);
    let caption = bodies.into_iter().flatten().collect();
    Ok(PictureControl { bin_id, width_hwpu, height_hwpu, shell, caption })
}

/// Which image a `<hp:pic>` shows (`<hc:img binaryItemIDRef="image1">`)
/// and how large (`<hp:curSz>`, or `<hp:orgSz>` in the many documents
/// that leave the former 0).
pub(crate) fn picture_basics(shell: &[String]) -> (u16, u32, u32) {
    let xml = shell.concat();
    let mut reader = Reader::from_str(&xml);
    let (mut bin_id, mut current, mut original) = (0, (0, 0), (0, 0));
    while let Ok(event) = reader.read_event() {
        let (Event::Start(e) | Event::Empty(e)) = &event else {
            if matches!(event, Event::Eof) {
                break;
            }
            continue;
        };
        let size = || (u32_attr(e, "width").unwrap_or(0), u32_attr(e, "height").unwrap_or(0));
        match local_name(e) {
            "curSz" => current = size(),
            "orgSz" => original = size(),
            "img" => {
                if let Some(id_ref) = string_attr(e, "binaryItemIDRef") {
                    bin_id = parse_hwpx_bin_id(&id_ref);
                }
            }
            _ => {}
        }
    }
    let or = |a: u32, b: u32| if a > 0 { a } else { b };
    (bin_id, or(current.0, original.0), or(current.1, original.1))
}

/// `"image12"` → `12`, and `"BIN000C"`, as the writer names the
/// pictures of an HWP5 document, too. Falls back to 0 for unrecognised
/// ids — the render path checks whether the binary entry actually
/// exists before emitting `<img>`.
fn parse_hwpx_bin_id(s: &str) -> u16 {
    let id = match s.strip_prefix("BIN") {
        Some(hex) => u16::from_str_radix(hex, 16).ok(),
        None => s.strip_prefix("image").and_then(|n| n.parse().ok()),
    };
    id.unwrap_or(0)
}

fn string_attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name.as_bytes() {
            return std::str::from_utf8(&attr.value).ok().map(|s| s.to_string());
        }
    }
    None
}

/// Parse one `<hp:tbl>` element. `rowCnt` / `colCnt` come from its
/// attributes; the body contains `<hp:tr>` → `<hp:tc>` → `<hp:subList>`
/// → nested paragraphs. `cellAddr` / `cellSpan` / `cellSz` sit as
/// siblings of `subList` inside each `<hp:tc>`.
fn parse_table<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
) -> Result<TableControl, IrError> {
    let rows = u32_attr(start, "rowCnt").unwrap_or(0) as u16;
    let cols = u32_attr(start, "colCnt").unwrap_or(0) as u16;

    let mut table = TableControl {
        rows,
        cols,
        // Table-level frame fill and cell gap. Dropping these to 0
        // loses the outer border style and (worse) lets the writer
        // fall back to a synthesised inner padding that re-wraps
        // every cell's text on re-layout.
        border_fill_id: u32_attr(start, "borderFillIDRef").unwrap_or(0) as u16,
        cell_spacing: u32_attr(start, "cellSpacing").unwrap_or(0) as i16,
        no_adjust: u32_attr(start, "noAdjust").unwrap_or(0) != 0,
        locked: u32_attr(start, "lock").unwrap_or(0) != 0,
        ..TableControl::default()
    };
    // Placement, split mode and header repeat, packed into the same
    // bit layout the HWP5 reader produces so the writer and the
    // Markdown carrier treat both sources alike.
    table.attribute = match string_attr(start, "pageBreak").as_deref() {
        Some("CELL") => 2,
        Some("TABLE") => 1,
        _ => 0,
    } | (u32_attr(start, "repeatHeader").unwrap_or(0) & 1) << 2;
    let mut layout = object_layout(start);
    let mut has_pos = false;
    // Which `extra_xml` slot the next unknown child belongs in.
    let mut slot = 0;

    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("table", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "tbl" => break,
            Event::Start(e) => match local_name(&e) {
                "tr" => {
                    slot = 2;
                    parse_row(reader, &mut table)?
                }
                // `<hp:tc>` can sit directly under `<hp:tbl>` in some
                // variants (no `<hp:tr>` wrapper). Accept both forms.
                "tc" => {
                    slot = 2;
                    let cell = parse_cell(reader, &e)?;
                    table.cells.push(cell);
                }
                _ => table.extra_xml[slot].push_str(&element_xml(reader, &e)?),
            },
            // `<hp:inMargin …/>` is an empty element directly under
            // `<hp:tbl>` — the table's inner cell padding.
            Event::Empty(e) if local_name(&e) == "inMargin" => {
                slot = slot.max(1);
                table.padding = [
                    u32_attr(&e, "left").unwrap_or(0) as i16,
                    u32_attr(&e, "right").unwrap_or(0) as i16,
                    u32_attr(&e, "top").unwrap_or(0) as i16,
                    u32_attr(&e, "bottom").unwrap_or(0) as i16,
                ];
            }
            Event::Empty(e) if matches!(local_name(&e), "sz" | "pos" | "outMargin") => {
                has_pos |= local_name(&e) == "pos";
                read_placement(&e, &mut layout);
            }
            Event::Empty(e) => {
                let mut xml = Writer::new(Vec::new());
                write_xml(&mut xml, Event::Empty(e))?;
                table.extra_xml[slot].push_str(&take_xml(&mut xml)?);
            }
            Event::Text(_) | Event::CData(_) => {}
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:tbl>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }

    // Without `<hp:pos>` there is no placement to speak of; leave
    // `layout` unset so the writer uses its inline-table defaults.
    if has_pos {
        table.layout = Some(layout);
    }
    // `row_cell_counts` isn't surfaced by HWPX (it's an HWP5-only
    // writer concern). Leave as empty — the MD/HTML exporters handle
    // that case via `t.cells` directly.
    Ok(table)
}

fn parse_row<R: BufRead>(
    reader: &mut Reader<R>,
    table: &mut TableControl,
) -> Result<(), IrError> {
    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("tr", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "tr" => break,
            Event::Start(e) => match local_name(&e) {
                "tc" => {
                    let cell = parse_cell(reader, &e)?;
                    table.cells.push(cell);
                }
                _ => skip_until_close(reader, e.name().as_ref())?,
            },
            Event::Empty(_) | Event::Text(_) | Event::CData(_) => {}
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:tr>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

fn parse_cell<R: BufRead>(
    reader: &mut Reader<R>,
    start: &BytesStart,
) -> Result<TableCell, IrError> {
    // `borderFillIDRef` on `<hp:tc>` drives the role classifier's bg-
    // tone fingerprint. Without it every HWPX cell would fingerprint
    // as `BgTone::None` and the classifier would fall through to its
    // position-only heuristic, labelling everything `value`.
    let border_fill_id = u32_attr(start, "borderFillIDRef").unwrap_or(0) as u16;
    let mut cell = TableCell {
        col_span: 1,
        row_span: 1,
        border_fill_id,
        // Same bits as the HWP5 list header: 3-4 line wrap, 5-6
        // vertical align, 16 own margin, 18 header (title) cell.
        property: (u32_attr(start, "hasMargin").unwrap_or(0) & 1) << 16
            | (u32_attr(start, "header").unwrap_or(0) & 1) << 18,
        name: start
            .attributes()
            .flatten()
            .find(|a| a.key.as_ref() == b"name")
            .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
            .filter(|v| !v.is_empty()),
        ..TableCell::default()
    };
    let mut buf = Vec::new();

    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("tc", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "tc" => break,
            Event::Start(e) => match local_name(&e) {
                "subList" => {
                    cell.property |= index_of(&e, "lineWrap", &["BREAK", "SQUEEZE", "KEEP"]) << 3
                        | match string_attr(&e, "vertAlign").as_deref() {
                            Some("TOP") => 0,
                            Some("BOTTOM") => 2,
                            _ => 1,
                        } << 5;
                    cell.paragraphs.extend(parse_sub_list(reader)?);
                    cell.para_count = cell.paragraphs.len() as i32;
                }
                _ => skip_until_close(reader, e.name().as_ref())?,
            },
            Event::Empty(e) => match local_name(&e) {
                "cellAddr" => {
                    cell.col = u32_attr(&e, "colAddr").unwrap_or(0) as u16;
                    cell.row = u32_attr(&e, "rowAddr").unwrap_or(0) as u16;
                }
                "cellSpan" => {
                    cell.col_span = u32_attr(&e, "colSpan").unwrap_or(1) as u16;
                    cell.row_span = u32_attr(&e, "rowSpan").unwrap_or(1) as u16;
                }
                "cellSz" => {
                    cell.width_hwpu = u32_attr(&e, "width").unwrap_or(0);
                    cell.height_hwpu = u32_attr(&e, "height").unwrap_or(0);
                }
                "cellMargin" => {
                    cell.padding_hwpu = [
                        u32_attr(&e, "left").unwrap_or(0) as u16,
                        u32_attr(&e, "right").unwrap_or(0) as u16,
                        u32_attr(&e, "top").unwrap_or(0) as u16,
                        u32_attr(&e, "bottom").unwrap_or(0) as u16,
                    ];
                }
                _ => {}
            },
            Event::Text(_) | Event::CData(_) => {}
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:tc>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(cell)
}

/// Paragraphs of a `<hp:subList>` (table cell, text box) up to its
/// close.
fn parse_sub_list<R: BufRead>(reader: &mut Reader<R>) -> Result<Vec<Paragraph>, IrError> {
    let mut paragraphs = Vec::new();
    let mut buf = Vec::new();
    // Cells never carry `<hp:secPr>` in practice; give parse_paragraph
    // a throwaway slot so its signature is satisfied.
    let mut scratch = SectionProperties::default();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("subList", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "subList" => break,
            Event::Start(e) => match local_name(&e) {
                "p" => {
                    let mut para = parse_paragraph(reader, &e, &mut scratch)?;
                    // Hangul leaves one-column definitions in cells;
                    // columns mean nothing there, so they are only kept.
                    let mut unused = Vec::new();
                    para.controls.retain(|c| match super::columns::definition(c) {
                        Some(data) => {
                            unused.push(InlineXml {
                                at: 0,
                                xml: super::columns::to_xml(data),
                                char_shape: None,
                            });
                            false
                        }
                        None => true,
                    });
                    para.inline_xml.splice(0..0, unused);
                    paragraphs.push(para);
                }
                _ => skip_until_close(reader, e.name().as_ref())?,
            },
            Event::Empty(_) | Event::Text(_) | Event::CData(_) => {}
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:subList>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(paragraphs)
}

/// Extract page dimensions + margins from a `<hp:secPr>` body. The
/// dims live on `<hp:pagePr>` (an empty element with `width` /
/// `height` attrs) plus its child `<hp:margin>` (left / right / top /
/// bottom). Everything else in `<hp:secPr>` is ignored.
fn parse_sec_pr<R: BufRead>(reader: &mut Reader<R>) -> Result<SectionProperties, IrError> {
    let mut props = SectionProperties::default();
    let mut buf = Vec::new();

    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("secPr", e))?
        {
            Event::End(e) if local_name_bytes(e.name().as_ref()) == "secPr" => break,
            // pagePr sometimes appears as non-empty with margin child.
            Event::Start(e) | Event::Empty(e) => match local_name(&e) {
                "pagePr" => {
                    props.page_width_hwpu = u32_attr(&e, "width").unwrap_or(0);
                    props.page_height_hwpu = u32_attr(&e, "height").unwrap_or(0);
                }
                "margin" => {
                    props.margins_hwpu = [
                        u32_attr(&e, "top").unwrap_or(0),
                        u32_attr(&e, "right").unwrap_or(0),
                        u32_attr(&e, "bottom").unwrap_or(0),
                        u32_attr(&e, "left").unwrap_or(0),
                    ];
                }
                _ => {}
            },
            Event::Eof => {
                return Err(IrError::Invalid(
                    "unexpected EOF inside <hp:secPr>".into(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(props)
}

/// Consume events until we hit the matching End tag. Handles nesting
/// of same-named elements by counting depth. Used for any Start event
/// whose contents we don't care about.
fn skip_until_close<R: BufRead>(
    reader: &mut Reader<R>,
    end_name: &[u8],
) -> Result<(), IrError> {
    let mut depth = 1;
    let mut buf = Vec::new();
    while depth > 0 {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("skip", e))?
        {
            Event::Start(e) if e.name().as_ref() == end_name => depth += 1,
            Event::End(e) if e.name().as_ref() == end_name => depth -= 1,
            Event::Eof => {
                return Err(IrError::Invalid(format!(
                    "EOF while skipping {}",
                    String::from_utf8_lossy(end_name)
                )));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// Local-part (prefix-stripped) of an XML tag name. HWPX uses a
/// handful of namespace prefixes (`hp:`, `hs:`, `hc:`, `hh:`, ...);
/// the local part is what carries the semantic distinction. Returned
/// string borrows from the `BytesStart`'s underlying buffer so no
/// allocation is needed on the hot parse path.
fn local_name<'a>(e: &'a BytesStart<'_>) -> &'a str {
    local_name_bytes(e.name().into_inner())
}

fn local_name_bytes(bytes: &[u8]) -> &str {
    let start = bytes.iter().position(|&b| b == b':').map(|i| i + 1).unwrap_or(0);
    std::str::from_utf8(&bytes[start..]).unwrap_or("")
}

/// Consume events inside a simple text-bearing element (`<hp:t>`)
/// until the matching end tag and return the accumulated text.
/// Handles Text, CData, and entity references; re-enters the parser
/// on nested non-text elements (treated as plain passthrough —
/// `<hp:t>` doesn't legitimately nest structural children).
///
/// `inside` gets what the text itself can't say, with the UTF-16
/// offset it stands at: highlighter marks, and how far a tab reaches
/// (the tab is in the text as well).
fn read_text_content<R: BufRead>(
    reader: &mut Reader<R>,
    local_end: &[u8],
    inside: &mut Vec<(u32, String)>,
) -> Result<String, IrError> {
    let mut out = String::new();
    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|e| xml_err("text", e))?
        {
            Event::Text(t) => {
                let s = t
                    .unescape()
                    .map_err(|e| xml_err("text unescape", e))?;
                out.push_str(&s);
            }
            Event::CData(c) => {
                out.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            // Hancom nests these inside `<hp:t>`:
            // `<hp:t>first<hp:lineBreak/>second</hp:t>`.
            Event::Empty(e) | Event::Start(e) if local_name(&e) == "lineBreak" => out.push('\n'),
            Event::Empty(e) | Event::Start(e) if local_name(&e) == "tab" => {
                let mut xml = Writer::new(Vec::new());
                write_xml(&mut xml, Event::Empty(e))?;
                let xml = take_xml(&mut xml)?;
                if xml != super::section_writer::PLAIN_TAB {
                    inside.push((utf16_len(&out), xml));
                }
                out.push('\t');
            }
            Event::Empty(e) | Event::Start(e) if local_name(&e) == "nbSpace" => {
                out.push('\u{00A0}')
            }
            Event::Empty(e) | Event::Start(e) if local_name(&e) == "fwSpace" => {
                out.push('\u{2003}')
            }
            Event::Empty(e) => {
                let mut xml = Writer::new(Vec::new());
                write_xml(&mut xml, Event::Empty(e))?;
                let xml = take_xml(&mut xml)?;
                if super::section_writer::stands_in_text(&xml) {
                    inside.push((utf16_len(&out), xml));
                }
            }
            Event::End(e) if local_name_bytes(e.name().as_ref()).as_bytes() == local_end => {
                break;
            }
            Event::Eof => {
                return Err(IrError::Invalid(format!(
                    "EOF in text element <{}>",
                    std::str::from_utf8(local_end).unwrap_or("?")
                )));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

/// Parse a numeric attribute. HWPX attributes for sizes and counts
/// are always decimal integers; non-integer values are treated as
/// missing.
/// Signed counterpart of [`u32_attr`] (offsets and z-order can be
/// negative).
fn i32_attr(e: &BytesStart<'_>, name: &str) -> Option<i32> {
    string_attr(e, name)?.trim().parse::<i64>().ok().map(|v| v as i32)
}

/// Position of attribute `name`'s value in `names`; 0 when absent or
/// unknown.
fn index_of(e: &BytesStart<'_>, name: &str, names: &[&str]) -> u32 {
    string_attr(e, name)
        .and_then(|v| names.iter().position(|n| *n == v))
        .unwrap_or(0) as u32
}

fn u32_attr(e: &BytesStart<'_>, name: &str) -> Option<u32> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name.as_bytes() {
            let v = std::str::from_utf8(&attr.value).ok()?;
            return v.trim().parse::<u32>().ok();
        }
    }
    None
}

fn xml_err(context: &str, e: quick_xml::Error) -> IrError {
    IrError::Invalid(format!("hwpx xml ({context}): {e}"))
}

/// UTF-16 code-unit length of a string — matches the coordinate
/// system HWP uses for `CharShapeRun::start` offsets. Sum is cheap:
/// each char contributes 1 or 2 code units.
fn utf16_len(s: &str) -> u32 {
    s.chars().map(|c| c.len_utf16() as u32).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_section_parses_to_empty() {
        let xml = r#"<?xml version="1.0"?><hs:sec xmlns:hs="x"/>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        assert_eq!(s.paragraphs.len(), 0);
    }

    #[test]
    fn one_paragraph_with_text_run() {
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hs="x" xmlns:hp="y">
              <hp:p id="1" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">
                <hp:run charPrIDRef="0"><hp:t>Hello HWPX</hp:t></hp:run>
              </hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        assert_eq!(s.paragraphs.len(), 1);
        assert_eq!(s.paragraphs[0].text, "Hello HWPX");
    }

    #[test]
    fn multiple_runs_concatenate_text() {
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hp="y">
              <hp:p>
                <hp:run><hp:t>창업</hp:t></hp:run>
                <hp:run><hp:t>도약패키지</hp:t></hp:run>
              </hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        assert_eq!(s.paragraphs[0].text, "창업도약패키지");
    }

    #[test]
    fn line_break_becomes_newline() {
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hp="y">
              <hp:p><hp:run><hp:t>A</hp:t><hp:lineBreak/><hp:t>B</hp:t></hp:run></hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        assert_eq!(s.paragraphs[0].text, "A\nB");
    }

    #[test]
    fn one_by_one_table_with_cell_text() {
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hp="y">
              <hp:p><hp:run><hp:tbl rowCnt="1" colCnt="1">
                <hp:tr><hp:tc>
                  <hp:subList><hp:p><hp:run><hp:t>cell</hp:t></hp:run></hp:p></hp:subList>
                  <hp:cellAddr colAddr="0" rowAddr="0"/>
                  <hp:cellSpan colSpan="1" rowSpan="1"/>
                  <hp:cellSz width="100" height="50"/>
                </hp:tc></hp:tr>
              </hp:tbl></hp:run></hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        let ctrl = &s.paragraphs[0].controls[0];
        let ControlKind::Table(t) = &ctrl.kind else {
            panic!("expected Table control");
        };
        assert_eq!(t.rows, 1);
        assert_eq!(t.cols, 1);
        assert_eq!(t.cells.len(), 1);
        assert_eq!(t.cells[0].paragraphs[0].text, "cell");
        assert_eq!(t.cells[0].width_hwpu, 100);
        assert_eq!(t.cells[0].height_hwpu, 50);
    }

    #[test]
    fn table_cell_span_and_addr_decoded() {
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hp="y">
              <hp:p><hp:run><hp:tbl rowCnt="2" colCnt="2">
                <hp:tr><hp:tc>
                  <hp:subList><hp:p><hp:run><hp:t>merged</hp:t></hp:run></hp:p></hp:subList>
                  <hp:cellAddr colAddr="0" rowAddr="0"/>
                  <hp:cellSpan colSpan="2" rowSpan="1"/>
                  <hp:cellSz width="200" height="50"/>
                </hp:tc></hp:tr>
              </hp:tbl></hp:run></hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        let ControlKind::Table(t) = &s.paragraphs[0].controls[0].kind else {
            panic!()
        };
        assert_eq!(t.cells[0].col_span, 2);
        assert_eq!(t.cells[0].row_span, 1);
    }

    #[test]
    fn sec_pr_populates_page_dims() {
        // A4 portrait: 59528 × 84168 HWPUNIT, 20mm / 15mm / 20mm / 15mm margins.
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hp="y">
              <hp:p>
                <hp:run>
                  <hp:secPr>
                    <hp:pagePr width="59528" height="84168">
                      <hp:margin top="5669" right="4251" bottom="5669" left="4251"/>
                    </hp:pagePr>
                  </hp:secPr>
                </hp:run>
              </hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        assert_eq!(s.properties.page_width_hwpu, 59528);
        assert_eq!(s.properties.page_height_hwpu, 84168);
        assert_eq!(s.properties.margins_hwpu, [5669, 4251, 5669, 4251]);
    }

    #[test]
    fn unknown_element_is_skipped() {
        let xml = r#"<?xml version="1.0"?>
            <hs:sec xmlns:hp="y">
              <hp:p>
                <hp:unknown>ignored<hp:nested>also</hp:nested></hp:unknown>
                <hp:run><hp:t>kept</hp:t></hp:run>
              </hp:p>
            </hs:sec>"#;
        let s = parse_section_xml(xml.as_bytes()).expect("parse");
        assert_eq!(s.paragraphs[0].text, "kept");
    }

    #[test]
    fn picture_ids_of_either_origin() {
        assert_eq!(parse_hwpx_bin_id("image12"), 12);
        assert_eq!(parse_hwpx_bin_id("BIN000C"), 12);
        assert_eq!(parse_hwpx_bin_id("other"), 0);
    }
}
