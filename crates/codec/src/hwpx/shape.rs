//! Text boxes (shapes holding paragraphs) and equations on the HWPX
//! side: the XML around their content.

use hwp_transpiler_core::ir::body::ObjectLayout;
use hwp_transpiler_core::ir::{EquationControl, Record};

use super::section_writer::escape_xml;

const CTRL_HEADER: u16 = 0x0047;
const LIST_HEADER: u16 = 0x0048;
const SHAPE_COMPONENT: u16 = 0x004C;
const SHAPE_COMPONENT_RECTANGLE: u16 = 0x004F;

const SUB_LIST_TAIL: &str = r#"linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">"#;

/// `<hp:sz>` / `<hp:pos>` / `<hp:outMargin>` for a placed object.
fn placement(l: &ObjectLayout) -> String {
    let a = l.attribute;
    let pick = |shift: u32, mask: u32, names: &[&'static str], default: &'static str| {
        names.get(((a >> shift) & mask) as usize).copied().unwrap_or(default)
    };
    let m = l.out_margin;
    format!(
        concat!(
            r#"<hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/>"#,
            r#"<hp:pos treatAsChar="{tac}" affectLSpacing="{als}" flowWithText="{fwt}" "#,
            r#"allowOverlap="{ovl}" holdAnchorAndSO="0" vertRelTo="{vrel}" horzRelTo="{hrel}" "#,
            r#"vertAlign="{valign}" horzAlign="{halign}" vertOffset="{voff}" horzOffset="{hoff}"/>"#,
            r#"<hp:outMargin left="{ml}" right="{mr}" top="{mt}" bottom="{mb}"/>"#,
        ),
        w = l.width.max(1),
        h = l.height.max(1),
        tac = a & 1,
        als = (a >> 2) & 1,
        fwt = (a >> 13) & 1,
        ovl = (a >> 14) & 1,
        vrel = pick(3, 3, &["PAPER", "PAGE", "PARA"], "PARA"),
        hrel = pick(8, 3, &["PAPER", "PAGE", "COLUMN", "PARA"], "PARA"),
        valign = pick(5, 7, &["TOP", "CENTER", "BOTTOM", "INSIDE", "OUTSIDE"], "TOP"),
        halign = pick(10, 7, &["LEFT", "CENTER", "RIGHT", "INSIDE", "OUTSIDE"], "LEFT"),
        // As for tables: negative offsets go out unsigned.
        voff = l.vert_offset as u32,
        hoff = l.horz_offset as u32,
        ml = m[0], mr = m[1], mt = m[2], mb = m[3],
    )
}

fn wrap_and_flow(l: &ObjectLayout) -> String {
    let wrap = match (l.attribute >> 21) & 7 {
        0 => "SQUARE",
        2 => "BEHIND_TEXT",
        3 => "IN_FRONT_OF_TEXT",
        _ => "TOP_AND_BOTTOM",
    };
    let flow = ["BOTH_SIDES", "LEFT_ONLY", "RIGHT_ONLY", "LARGEST_ONLY"]
        [((l.attribute >> 24) & 3) as usize];
    format!(r#"textWrap="{wrap}" textFlow="{flow}""#)
}

fn color_hex(c: u32) -> String {
    format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF)
}

/// Inline, wrap above and below, anchored to the paragraph.
fn inline_layout(width: u32, height: u32, margin: u16) -> ObjectLayout {
    ObjectLayout {
        attribute: 1 | 2 << 3 | 3 << 8 | 1 << 13 | 1 << 21,
        width,
        height,
        out_margin: [margin, margin, 0, 0],
        ..ObjectLayout::default()
    }
}

/// `<hp:equation>`. The object's comment (alternative text) is the one
/// thing the IR doesn't hold and this can't restore.
pub(crate) fn emit_equation(eq: &EquationControl, out: &mut String) {
    let size = if eq.size_hwpu > 0 { eq.size_hwpu } else { 1000 };
    // From scratch the extent is a guess; Hancom measures the script
    // again when the equation is edited.
    let layout = eq.layout.unwrap_or_else(|| {
        let glyphs = eq.script.chars().filter(|c| !c.is_whitespace()).count().max(1) as u32;
        inline_layout(glyphs * size as u32 / 2, size as u32 * 2, 56)
    });
    out.push_str(&format!(
        concat!(
            r#"<hp:equation id="0" zOrder="{z}" numberingType="EQUATION" {wrap} lock="0" "#,
            r#"dropcapstyle="None" version="{version}" baseLine="{base}" textColor="{color}" "#,
            r#"baseUnit="{size}" lineMode="{mode}" font="{font}">{placement}"#,
            r#"<hp:script>{script}</hp:script></hp:equation>"#,
        ),
        z = layout.z_order,
        wrap = wrap_and_flow(&layout),
        version = escape_xml(eq.version.as_deref().unwrap_or("Equation Version 60")),
        base = if eq.baseline != 0 { eq.baseline } else { 85 },
        color = color_hex(eq.color),
        size = size,
        mode = if eq.line_mode { "LINE" } else { "CHAR" },
        font = escape_xml(eq.font.as_deref().unwrap_or("HancomEQN")),
        placement = placement(&layout),
        script = escape_xml(&eq.script),
    ));
}

/// A plain bordered box in the text line, for text boxes whose shape
/// is unknown.
pub(crate) fn default_shell() -> Vec<String> {
    let layout = inline_layout(14000, 4000, 0);
    rect_shell(&layout, &Geometry::plain(&layout), &TextFrame::default())
}

/// Describe an HWP5 text box as `<hp:rect>`. `records` starts at the
/// control's CTRL_HEADER.
///
/// Rectangles come back exactly but for gradient and picture fills. An
/// ellipse or polygon keeps its size, place, border and text and turns
/// rectangular; a group becomes one box holding all of its texts.
pub(crate) fn shell_from_hwp5(records: &[Record], bodies: usize) -> Vec<String> {
    let find = |tag: u16| records.iter().find(|r| r.tag == tag);
    let layout = find(CTRL_HEADER)
        .and_then(|r| ObjectLayout::parse(r.data.get(4..)?))
        .unwrap_or_else(|| inline_layout(14000, 4000, 0));
    let base = records.first().map_or(0, |r| r.level);
    let component = find(SHAPE_COMPONENT);
    let mut geometry = component
        .and_then(|r| Geometry::parse(&r.data))
        .unwrap_or_else(|| Geometry::plain(&layout));
    if let Some(r) = find(SHAPE_COMPONENT_RECTANGLE) {
        geometry.read_corners(&r.data);
    }
    let frame = records
        .iter()
        .find(|r| r.tag == LIST_HEADER && r.level > base + 1)
        .and_then(|r| TextFrame::parse(&r.data))
        .unwrap_or_default();
    let mut shell = rect_shell(&layout, &geometry, &frame);
    for _ in 1..bodies {
        shell.insert(1, String::new());
    }
    shell
}

/// Rewrite attribute `name` of the first `<tag>` in the shell. `None`
/// from `value` leaves it alone.
pub(crate) fn set_attr(
    shell: &mut [String],
    tag: &str,
    name: &str,
    value: impl Fn(&str) -> Option<String>,
) {
    let (open, key) = (format!("<{tag} "), format!(" {name}=\""));
    for part in shell {
        let Some(at) = part.find(&open) else { continue };
        let end = part[at..].find('>').map_or(part.len(), |i| at + i);
        let Some(from) = part[at..end].find(&key).map(|i| at + i + key.len()) else { return };
        let Some(to) = part[from..end].find('"').map(|i| from + i) else { return };
        if let Some(new) = value(&part[from..to]) {
            part.replace_range(from..to, &new);
        }
        return;
    }
}

/// Give a picture another size on the page. Crop and corners count in
/// the image's own units and stay; its scaling takes up the change.
pub(crate) fn resize_picture(shell: &mut [String], from: (u32, u32), to: (u32, u32)) {
    for tag in ["hp:curSz", "hp:sz"] {
        set_attr(shell, tag, "width", |_| Some(to.0.max(1).to_string()));
        set_attr(shell, tag, "height", |_| Some(to.1.max(1).to_string()));
    }
    for (scale, center, from, to) in [("e1", "centerX", from.0, to.0), ("e5", "centerY", from.1, to.1)] {
        let ratio = f64::from(to.max(1)) / f64::from(from.max(1));
        set_attr(shell, "hc:scaMatrix", scale, |v| Some(format!("{:.6}", v.parse::<f64>().ok()? * ratio)));
        set_attr(shell, "hp:rotationInfo", center, |v| {
            Some(((v.parse::<f64>().ok()? * ratio).round() as i64).to_string())
        });
    }
}

/// Split a picture without a caption where its caption goes.
pub(crate) fn open_caption(shell: &mut Vec<String>, width: u32) {
    let Some(first) = shell.first_mut() else { return };
    let Some(at) = first
        .find("<hp:outMargin")
        .and_then(|i| first[i..].find("/>").map(|end| i + end + 2))
    else {
        return;
    };
    let rest = first.split_off(at);
    first.push_str(&format!(
        concat!(
            r#"<hp:caption side="BOTTOM" fullSz="0" width="8504" gap="850" lastWidth="{}">"#,
            r#"<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" {}"#,
        ),
        width.max(1),
        SUB_LIST_TAIL,
    ));
    shell.insert(1, format!("</hp:subList></hp:caption>{rest}"));
}

struct TextFrame {
    property: u32,
    margin: [u16; 4],
    last_width: u32,
}

impl Default for TextFrame {
    fn default() -> Self {
        // Centred, 1 mm all round: what a newly drawn box gets.
        Self { property: 1 << 5, margin: [283; 4], last_width: 0 }
    }
}

impl TextFrame {
    /// LIST_HEADER: i32 paragraph count, u32 property, 4 × u16 margin,
    /// u32 text width.
    fn parse(d: &[u8]) -> Option<Self> {
        let h = |i: usize| Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?));
        let u = |i: usize| Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?));
        Some(Self {
            property: u(4)?,
            margin: [h(8)?, h(10)?, h(12)?, h(14)?],
            last_width: u(16)?,
        })
    }
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

struct Geometry {
    offset: (i32, i32),
    original: (u32, u32),
    current: (u32, u32),
    flip: u32,
    angle: u16,
    center: (i32, i32),
    /// Translation, then a scale and a rotation per grouping level.
    matrices: Vec<[f64; 6]>,
    line_color: u32,
    line_width: i32,
    line_property: u32,
    outline: u8,
    /// Face colour, hatch colour, hatch style.
    solid_fill: Option<(u32, u32, i32)>,
    instance: u32,
    /// Corner rounding in percent.
    ratio: u8,
    corners: [(i32, i32); 4],
}

impl Geometry {
    fn plain(l: &ObjectLayout) -> Self {
        let (w, h) = (l.width.max(1), l.height.max(1));
        Self {
            offset: (0, 0),
            original: (w, h),
            current: (w, h),
            flip: 0,
            angle: 0,
            center: (w as i32 / 2, h as i32 / 2),
            matrices: vec![IDENTITY; 3],
            line_color: 0,
            line_width: 33,
            line_property: 1 | 1 << 6 | 4 << 22 | 4 << 26 | 3 << 30,
            outline: 0,
            solid_fill: None,
            instance: 0,
            ratio: 0,
            corners: rect_corners(w, h),
        }
    }

    /// SHAPE_COMPONENT of a top-level object: the id twice, offsets,
    /// group level and version, sizes, flip, rotation, matrices, then
    /// border, fill and shadow.
    fn parse(d: &[u8]) -> Option<Self> {
        let u = |i: usize| Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?));
        let h = |i: usize| Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?));
        let original = (u(20)?, u(24)?);
        let mut g = Self {
            offset: (u(8)? as i32, u(12)? as i32),
            original,
            current: (u(28)?, u(32)?),
            flip: u(36)?,
            angle: h(40)?,
            center: (u(42)? as i32, u(46)? as i32),
            matrices: Vec::new(),
            line_color: 0,
            line_width: 0,
            line_property: 0,
            outline: 0,
            solid_fill: None,
            instance: 0,
            ratio: 0,
            corners: rect_corners(original.0, original.1),
        };
        let mut at = 52;
        for _ in 0..1 + 2 * h(50)? as usize {
            let raw = d.get(at..at + 48)?;
            let mut m = [0f64; 6];
            for (v, b) in m.iter_mut().zip(raw.chunks_exact(8)) {
                *v = f64::from_le_bytes(b.try_into().unwrap());
            }
            g.matrices.push(m);
            at += 48;
        }
        // Everything from here on has a sane default if it is missing.
        if let (Some(color), Some(width), Some(property)) = (u(at), u(at + 4), u(at + 8)) {
            g.line_color = color;
            g.line_width = width as i32;
            g.line_property = property;
            g.outline = d.get(at + 12).copied().unwrap_or(0);
        }
        at += 13;
        let kind = u(at).unwrap_or(0);
        if kind == 1 {
            if let (Some(face), Some(hatch), Some(style)) = (u(at + 4), u(at + 8), u(at + 12)) {
                g.solid_fill = Some((face, hatch, style as i32));
            }
        }
        // The shadow block (type, colour, two offsets) and the instance
        // id close the record, followed by two alpha bytes.
        if kind <= 1 && d.len() >= at + 26 {
            g.instance = u(d.len() - 6).unwrap_or(0);
        }
        Some(g)
    }

    /// SHAPE_COMPONENT_RECTANGLE: u8 rounding, 4 × (i32 x, i32 y).
    fn read_corners(&mut self, d: &[u8]) {
        if d.len() < 33 {
            return;
        }
        self.ratio = d[0];
        for (i, c) in self.corners.iter_mut().enumerate() {
            let at = |k: usize| i32::from_le_bytes(d[k..k + 4].try_into().unwrap());
            *c = (at(1 + i * 8), at(5 + i * 8));
        }
    }
}

fn rect_corners(w: u32, h: u32) -> [(i32, i32); 4] {
    let (w, h) = (w as i32, h as i32);
    [(0, 0), (w, 0), (w, h), (0, h)]
}

fn rect_shell(l: &ObjectLayout, g: &Geometry, f: &TextFrame) -> Vec<String> {
    let matrix = |name: &str, m: &[f64; 6]| {
        // Stored values are f32 in disguise often enough that Hancom
        // itself prints them at that precision.
        let v: Vec<String> = m
            .iter()
            .enumerate()
            .map(|(i, v)| format!(r#"e{}="{}""#, i + 1, *v as f32))
            .collect();
        format!("<hc:{name} {}/>", v.join(" "))
    };
    let mut rendering = matrix("transMatrix", g.matrices.first().unwrap_or(&IDENTITY));
    for pair in g.matrices.get(1..).unwrap_or(&[]).chunks(2) {
        rendering.push_str(&matrix("scaMatrix", &pair[0]));
        rendering.push_str(&matrix("rotMatrix", pair.get(1).unwrap_or(&IDENTITY)));
    }

    let p = g.line_property;
    let style = [
        "NONE", "SOLID", "DOT", "DASH", "DASH_DOT", "DASH_DOT_DOT", "LONG_DASH", "CIRCLE",
        "DOUBLE_SLIM", "SLIM_THICK", "THICK_SLIM", "SLIM_THICK_SLIM",
    ]
    .get((p & 0x3F) as usize)
    .copied()
    .unwrap_or("SOLID");
    let arrow = |v: u32| {
        ["NORMAL", "ARROW", "SPEAR", "CONCAVE_ARROW", "EMPTY_DIAMOND", "EMPTY_CIRCLE", "EMPTY_BOX"]
            .get(v as usize)
            .copied()
            .unwrap_or("NORMAL")
    };
    let arrow_size = |v: u32| {
        [
            "SMALL_SMALL", "SMALL_MEDIUM", "SMALL_LARGE", "MEDIUM_SMALL", "MEDIUM_MEDIUM",
            "MEDIUM_LARGE", "LARGE_SMALL", "LARGE_MEDIUM", "LARGE_LARGE",
        ]
        .get(v as usize)
        .copied()
        .unwrap_or("MEDIUM_MEDIUM")
    };
    let fill = match g.solid_fill {
        Some((face, hatch, style)) => {
            let face = if face == u32::MAX { "none".into() } else { color_hex(face) };
            let hatch_style = [
                "HORIZONTAL", "VERTICAL", "BACK_SLASH", "SLASH", "CROSS", "CROSS_DIAGONAL",
            ]
            .get(style as usize)
            .map(|s| format!(r#" hatchStyle="{s}""#))
            .unwrap_or_default();
            format!(
                r#"<hc:fillBrush><hc:winBrush faceColor="{face}" hatchColor="{}"{hatch_style} alpha="0"/></hc:fillBrush>"#,
                color_hex(hatch)
            )
        }
        None => String::new(),
    };
    let corners: String = g
        .corners
        .iter()
        .enumerate()
        .map(|(i, (x, y))| format!(r#"<hc:pt{i} x="{x}" y="{y}"/>"#))
        .collect();

    let open = format!(
        concat!(
            r#"<hp:rect id="0" zOrder="{z}" numberingType="PICTURE" {wrap} lock="0" "#,
            r#"dropcapstyle="None" href="" groupLevel="0" instid="{inst}" ratio="{ratio}">"#,
            r#"<hp:offset x="{ox}" y="{oy}"/><hp:orgSz width="{gw}" height="{gh}"/>"#,
            r#"<hp:curSz width="{cw}" height="{ch}"/>"#,
            r#"<hp:flip horizontal="{fh}" vertical="{fv}"/>"#,
            r#"<hp:rotationInfo angle="{angle}" centerX="{cx}" centerY="{cy}" rotateimage="0"/>"#,
            r#"<hp:renderingInfo>{rendering}</hp:renderingInfo>"#,
            r#"<hp:lineShape color="{lc}" width="{lw}" style="{ls}" endCap="{cap}" "#,
            r#"headStyle="{hs}" tailStyle="{ts}" headfill="{hf}" tailfill="{tf}" "#,
            r#"headSz="{hz}" tailSz="{tz}" outlineStyle="{os}" alpha="0"/>{fill}"#,
            r#"<hp:drawText lastWidth="{last}" name="" editable="0">"#,
            r#"<hp:subList id="" textDirection="{dir}" lineWrap="{lwrap}" vertAlign="{va}" {tail}"#,
        ),
        z = l.z_order,
        wrap = wrap_and_flow(l),
        inst = g.instance,
        ratio = g.ratio,
        ox = g.offset.0, oy = g.offset.1,
        gw = g.original.0, gh = g.original.1,
        cw = g.current.0, ch = g.current.1,
        fh = g.flip & 1,
        fv = (g.flip >> 1) & 1,
        angle = g.angle,
        cx = g.center.0, cy = g.center.1,
        lc = color_hex(g.line_color),
        lw = g.line_width,
        ls = style,
        cap = if (p >> 6) & 0xF == 0 { "ROUND" } else { "FLAT" },
        hs = arrow((p >> 10) & 0x3F),
        ts = arrow((p >> 16) & 0x3F),
        hz = arrow_size((p >> 22) & 0xF),
        tz = arrow_size((p >> 26) & 0xF),
        hf = (p >> 30) & 1,
        tf = (p >> 31) & 1,
        os = match g.outline { 1 => "OUTER", 2 => "INNER", _ => "NORMAL" },
        last = f.last_width,
        dir = if f.property & 7 == 1 { "VERTICAL" } else { "HORIZONTAL" },
        lwrap = match (f.property >> 3) & 3 { 1 => "SQUEEZE", 2 => "KEEP", _ => "BREAK" },
        va = match (f.property >> 5) & 3 { 1 => "CENTER", 2 => "BOTTOM", _ => "TOP" },
        tail = SUB_LIST_TAIL,
        rendering = rendering,
        fill = fill,
    );
    let m = f.margin;
    let close = format!(
        r#"</hp:subList><hp:textMargin left="{}" right="{}" top="{}" bottom="{}"/></hp:drawText>{corners}{}</hp:rect>"#,
        m[0], m[1], m[2], m[3], placement(l),
    );
    vec![open, close]
}
