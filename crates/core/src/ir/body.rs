//! BodyText IR — sections → paragraphs → (text, char-shape runs, line segments,
//! controls). Controls embed tables, equations, pictures, shapes, footnotes,
//! and anything else HWP treats as an inline object.

use serde::{Deserialize, Serialize};

use super::doc_info::Record;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Section {
    pub properties: SectionProperties,
    pub paragraphs: Vec<Paragraph>,
    /// Records that belong to the section as a whole (e.g. LIST_HEADER /
    /// PAGE_DEF / FOOTNOTE_SHAPE preceding the first paragraph), kept
    /// verbatim until typed encoders promote them out.
    pub raw_records: Vec<Record>,
    /// Exact stream bytes as read (raw DEFLATE when FileHeader.compressed
    /// is set). Verbatim-if-unchanged write path; cleared by mutation.
    pub stream_bytes: Option<Vec<u8>>,
    /// Verbatim `<hp:secPr …>…</hp:secPr>` fragment from an HWPX
    /// source. Page geometry (size, margins, gutter, header/footer
    /// heights, page borders) lives here in far more detail than
    /// `SectionProperties` models; the section writer splices this
    /// into rebuilt sections instead of synthesising an A4 default,
    /// so re-laid-out documents keep the original body width and
    /// line wrapping. `None` for HWP5 sources and from-scratch docs.
    #[serde(default)]
    pub sec_pr_xml: Option<String>,
}

impl Section {
    /// Mutable access to paragraphs. Clears `stream_bytes` so the writer
    /// re-encodes from the current paragraph list (applying typed-field
    /// edits) instead of emitting the cached verbatim bytes. Mirrors
    /// [`DocInfo::records_mut`](super::doc_info::DocInfo::records_mut).
    pub fn paragraphs_mut(&mut self) -> &mut Vec<Paragraph> {
        self.stream_bytes = None;
        &mut self.paragraphs
    }

    /// Explicit invalidation of the verbatim cache. Use when you mutate
    /// typed paragraph / control fields directly (e.g.
    /// `section.paragraphs[0].header.char_count = 5`) without going
    /// through `paragraphs_mut`.
    pub fn invalidate_verbatim(&mut self) {
        self.stream_bytes = None;
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SectionProperties {
    pub page_width_hwpu: u32,
    pub page_height_hwpu: u32,
    /// `[top, right, bottom, left]` margins in HWPUNIT (1 pt = 100 HWPUNIT).
    pub margins_hwpu: [u32; 4],
    pub columns: u16,
}

/// HWP5 ParagraphHeader (tag 0x0042). The section stream is a flat record
/// sequence where each PARA_HEADER starts a paragraph; records that follow
/// (up to the next PARA_HEADER) carry text, shape runs, line segments, and
/// inline controls for that paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ParagraphHeader {
    /// Raw `char_count` field. Top bit is a marker (use `real_char_count`
    /// for the UTF-16 code-unit count).
    pub char_count: u32,
    /// Bitfield indicating which optional control records follow.
    pub control_mask: u32,
    pub para_shape_id: u16,
    pub style_id: u8,
    /// Column/page/section break kind (0 = none).
    pub divide_sort: i8,
    pub char_shape_count: u16,
    pub range_tag_count: u16,
    pub line_align_count: u16,
    pub instance_id: u32,
    /// Present in HWP 5.0.3.2+.
    pub change_tracking_merged: Option<u16>,
    /// Start this paragraph on a new page (`<hp:p pageBreak="1">` in
    /// HWPX; bit 2 of `divide_sort` in HWP5). Kept as its own field
    /// so the HWPX round-trip doesn't depend on HWP5 bit semantics.
    #[serde(default)]
    pub page_break_before: bool,
}

impl ParagraphHeader {
    /// Actual UTF-16 code-unit count, stripping the top-bit marker that
    /// HWP5 uses for flags like "last paragraph in stream".
    pub fn real_char_count(&self) -> u32 {
        self.char_count & 0x7FFF_FFFF
    }
    /// Start this paragraph in the next column (`<hp:p columnBreak>`):
    /// bit 3 of `divide_sort`, whatever the source.
    pub fn column_break_before(&self) -> bool {
        self.divide_sort & 0x08 != 0
    }
    pub fn set_column_break_before(&mut self, on: bool) {
        self.divide_sort = self.divide_sort & !0x08 | (on as i8) << 3;
    }
    /// Whether the top-bit marker is set. Exact semantics vary across HWP5
    /// revisions; preserved so the writer can round-trip the flag.
    pub fn has_marker_bit(&self) -> bool {
        self.char_count & 0x8000_0000 != 0
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Paragraph {
    pub header: ParagraphHeader,
    /// Decoded text. Extended 16-byte control markers are replaced with
    /// U+FFFC (Object Replacement Character); inline controls (TAB, NBSP,
    /// LINE_BREAK, ...) are converted to their Unicode equivalents.
    pub text: String,
    pub char_shape_runs: Vec<CharShapeRun>,
    pub line_segments: Vec<LineSegment>,
    pub controls: Vec<Control>,
    /// All non-header records belonging to this paragraph, held verbatim
    /// until their typed encoders land.
    pub raw_records: Vec<Record>,
    /// HWPX elements in the paragraph that have no typed form: fields,
    /// automatic numbers, notes, headers, shapes without text.
    #[serde(default)]
    pub inline_xml: Vec<InlineXml>,
}

/// An HWPX element kept as it was written, in document order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InlineXml {
    /// UTF-16 offset in `Paragraph::text` it stands before; anything
    /// past the text means its end.
    pub at: u32,
    pub xml: String,
    /// Character shape of the run it stands in. Tells apart the runs
    /// meeting at `at`: an element takes no room in the text, so there
    /// can be several. `None` for the one the text there has.
    #[serde(default)]
    pub char_shape: Option<u32>,
}

/// PARA_CHAR_SHAPE (tag 0x0044) entry. Each paragraph has N runs; each run
/// applies `char_shape_id` from `start` (UTF-16 code-unit offset) until the
/// next run (or end of paragraph).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharShapeRun {
    pub start: u32,
    /// Stored as u32 in PARA_CHAR_SHAPE, resolved via `doc.doc_info.char_shapes[id]`.
    pub char_shape_id: u32,
}

/// PARA_LINE_SEG (tag 0x0045) entry — one per line as laid out at save time.
/// Fields are HWPUNIT (1 pt = 100 HWPUNIT).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LineSegment {
    /// UTF-16 code-unit offset of the first char on this line.
    pub text_start: u32,
    pub vertical_position_hwpu: i32,
    pub line_height_hwpu: i32,
    pub text_height_hwpu: i32,
    pub baseline_distance_hwpu: i32,
    pub line_spacing_hwpu: i32,
    pub start_x_hwpu: i32,
    pub width_hwpu: i32,
    /// Flag bits (alignment, first-line etc.).
    pub tag: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Control {
    pub kind: ControlKind,
    /// Caption text authored for this control. Populated for any
    /// graphic-shape-object (`gso `) — not just pictures — from the
    /// gso container's optional LIST_HEADER sub-paragraph. `None` when
    /// the control has no caption or isn't a gso. Lives on the
    /// wrapper (not on the `Picture`/`Equation` variant) so non-
    /// picture shapes (line / rectangle / OLE) can surface their
    /// captions too without introducing a dedicated variant per
    /// shape type.
    pub caption_text: Option<String>,
}

impl Default for ControlKind {
    fn default() -> Self {
        ControlKind::Unknown { code: [0; 4], data: Vec::new() }
    }
}

impl ControlKind {
    /// The paragraph lists inside this control: a table's cells, a text
    /// box's bodies, a picture's caption.
    pub fn paragraph_lists(&self) -> Vec<&Vec<Paragraph>> {
        match self {
            ControlKind::Table(t) => t.cells.iter().map(|c| &c.paragraphs).collect(),
            ControlKind::TextBox(b) => b.bodies.iter().collect(),
            ControlKind::Picture(p) => vec![&p.caption],
            ControlKind::Equation(_) | ControlKind::Unknown { .. } => Vec::new(),
        }
    }

    pub fn paragraph_lists_mut(&mut self) -> Vec<&mut Vec<Paragraph>> {
        match self {
            ControlKind::Table(t) => t.cells.iter_mut().map(|c| &mut c.paragraphs).collect(),
            ControlKind::TextBox(b) => b.bodies.iter_mut().collect(),
            ControlKind::Picture(p) => vec![&mut p.caption],
            ControlKind::Equation(_) | ControlKind::Unknown { .. } => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlKind {
    Table(TableControl),
    Equation(EquationControl),
    Picture(PictureControl),
    /// A drawing object with paragraphs inside it.
    TextBox(TextBoxControl),
    Unknown { code: [u8; 4], data: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TableControl {
    /// Flags: page_break behaviour, repeat_header, ...
    pub attribute: u32,
    pub rows: u16,
    pub cols: u16,
    pub cell_spacing: i16,
    /// `[left, right, top, bottom]` inner padding in HWPUNIT.
    pub padding: [i16; 4],
    /// Cell count per row (HWP tables can have ragged rows when merged).
    pub row_cell_counts: Vec<u16>,
    pub border_fill_id: u16,
    /// HWP 5.0.1.0+. Each zone is a rectangular region within the table
    /// overridden by a different BorderFill.
    pub valid_zones: Vec<ValidZone>,
    pub cells: Vec<TableCell>,
    /// Placement of the table object itself (HWP5 control header):
    /// inline vs. floating, anchor offsets, outer margins. `None` for
    /// tables that didn't come from a document carrying it.
    #[serde(default)]
    pub layout: Option<ObjectLayout>,
    /// Cell sizes are locked (`<hp:tbl noAdjust="1">`).
    #[serde(default)]
    pub no_adjust: bool,
    /// Protected from being moved or resized (HWPX `lock`).
    #[serde(default)]
    pub locked: bool,
    /// Children of `<hp:tbl>` without a typed form (caption, zones,
    /// label sheet), verbatim: those before `<hp:inMargin>`, those
    /// between it and the rows, those after the rows.
    #[serde(default)]
    pub extra_xml: [String; 3],
}

/// HWP5 "개체 공통 속성" — the common header every placed object
/// (table, picture, shape) starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ObjectLayout {
    /// Bit 0 treat-as-char, 2 affect line spacing, 3-4 vertical
    /// anchor, 5-7 vertical align, 8-9 horizontal anchor, 10-12
    /// horizontal align, 13 flow with text, 14 allow overlap,
    /// 21-23 text wrap, 24-25 text flow.
    pub attribute: u32,
    pub vert_offset: i32,
    pub horz_offset: i32,
    pub width: u32,
    pub height: u32,
    pub z_order: i32,
    /// `[left, right, top, bottom]` outer margin in HWPUNIT.
    pub out_margin: [u16; 4],
}

impl ObjectLayout {
    /// Parse from a control header body (the bytes after the 4-byte
    /// control id). `None` when too short.
    pub fn parse(body: &[u8]) -> Option<Self> {
        if body.len() < 32 {
            return None;
        }
        let u = |i: usize| u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
        let h = |i: usize| u16::from_le_bytes(body[i..i + 2].try_into().unwrap());
        Some(Self {
            attribute: u(0),
            vert_offset: u(4) as i32,
            horz_offset: u(8) as i32,
            width: u(12),
            height: u(16),
            z_order: u(20) as i32,
            out_margin: [h(24), h(26), h(28), h(30)],
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ValidZone {
    pub start_col: u16,
    pub start_row: u16,
    pub end_col: u16,
    pub end_row: u16,
    pub border_fill_id: u16,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TableCell {
    /// Paragraph count for this cell's `ParagraphList`. Stored as `i32` in
    /// HWP5 (sInt4); kept here so `paragraphs.len()` and the on-disk count
    /// can be reconciled if/when the cell is mutated.
    pub para_count: i32,
    /// `ListHeaderProperty` bitfield (text direction, line break behaviour,
    /// vertical alignment, ...). Held opaque until typed.
    pub property: u32,
    pub col: u16,
    pub row: u16,
    pub col_span: u16,
    pub row_span: u16,
    pub width_hwpu: u32,
    pub height_hwpu: u32,
    /// `[left, right, top, bottom]` inner padding (HWPUNIT).
    pub padding_hwpu: [u16; 4],
    pub border_fill_id: u16,
    /// Text-region width (HWPUNIT) — `width - leftMargin - rightMargin`.
    /// Stored explicitly because hwplib's writer always emits it.
    pub text_width_hwpu: u32,
    pub paragraphs: Vec<Paragraph>,
    /// Field name programs fill the cell in by (HWPX `name`).
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EquationControl {
    pub script: String,
    pub font: Option<String>,
    pub size_hwpu: i32,
    /// Placement, as for tables. `None` for equations built from
    /// scratch, which are written inline.
    #[serde(default)]
    pub layout: Option<ObjectLayout>,
    /// Baseline position in percent of the height.
    #[serde(default)]
    pub baseline: i32,
    /// `0x00BBGGRR`, as in `CharShape::color`.
    #[serde(default)]
    pub color: u32,
    /// Script dialect, e.g. `Equation Version 60`.
    #[serde(default)]
    pub version: Option<String>,
    /// Laid out as a whole line rather than as a character.
    #[serde(default)]
    pub line_mode: bool,
}

/// A shape (rectangle, ellipse, group, …) that holds text.
///
/// Only the text is typed. Everything about the shape itself — size,
/// border, fill, placement — rides along as the HWPX XML around it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TextBoxControl {
    /// The shape's HWPX element with each text body cut out: body `i`
    /// goes between `shell[i]` and `shell[i + 1]`.
    pub shell: Vec<String>,
    /// One paragraph list per text body; a group can hold several.
    pub bodies: Vec<Vec<Paragraph>>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PictureControl {
    /// `binItemID` from the picture's `SHAPE_COMPONENT_PICTURE` record's
    /// `PictureInfo` block. Cross-references `DocInfo.bin_data[i]
    /// .bin_data_id` to find the matching `/BinData/BIN<id>.<ext>` entry
    /// in `IrDocument.bin_data`.
    pub bin_id: u16,
    pub width_hwpu: u32,
    pub height_hwpu: u32,
    /// The `<hp:pic>` element, for its crop, placement and effects. Cut
    /// in two around the caption's paragraphs when there is a caption;
    /// empty when the source wasn't HWPX. The three fields above win
    /// where they say something else.
    #[serde(default)]
    pub shell: Vec<String>,
    #[serde(default)]
    pub caption: Vec<Paragraph>,
    // Caption text formerly lived here; moved up to `Control.caption_text`
    // so non-picture gsos (line / rectangle / OLE / …) can surface theirs
    // too, with a single IR field rather than one per shape variant.
}
