//! Equations, text boxes, columns, table anchors and extra sections must
//! survive HWP(X) → MD → HWPX. Each used to vanish without a word; the fixtures are the
//! documents that showed it (see `fixtures/README.md`).

use hwp_transpiler_codec::export::markdown::{
    to_markdown, to_markdown_export, AssetMode, LlmOptions, MdOptions,
};
use hwp_transpiler_codec::hwp::{HwpReader, HwpWriter};
use hwp_transpiler_codec::hwpx::skeleton::bundle_default_skeleton;
use hwp_transpiler_codec::hwpx::zip_reader::HwpxArchive;
use hwp_transpiler_codec::hwpx::{HwpxReader, HwpxWriter};
use hwp_transpiler_codec::import::markdown::from_markdown;
use hwp_transpiler_core::ir::{
    ControlKind, EquationControl, IrDocument, Paragraph, Reader, TextBoxControl, Writer,
};

fn load(name: &str) -> IrDocument {
    let path = format!("{}/tests/fixtures/hwp-samples/{name}", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(path).expect("fixture");
    if name.ends_with(".hwpx") { HwpxReader.read(&bytes) } else { HwpReader.read(&bytes) }
        .expect("read")
}

/// The CLI's `--llm --split-assets`, with or without `--editable`, as
/// the single string `md-to-hwpx` ends up parsing.
fn to_llm(doc: &IrDocument, editable: bool) -> String {
    let opts = MdOptions {
        llm: Some(LlmOptions::default()),
        asset_mode: AssetMode::Split,
        skip_section_bytes: editable,
        ..MdOptions::default()
    };
    let out = to_markdown_export(doc, &opts);
    // Same join as the CLI, footer marker included in `assets`.
    format!("{}\n\n{}", out.main, out.assets.unwrap_or_default())
}

fn restore_bytes(md: &str) -> Vec<u8> {
    let mut doc = from_markdown(md).expect("import");
    bundle_default_skeleton(&mut doc);
    HwpxWriter.write(&doc).expect("write")
}

fn restore(md: &str) -> IrDocument {
    HwpxReader.read(&restore_bytes(md)).expect("re-read")
}

fn walk<'a>(paragraphs: &'a [Paragraph], f: &mut impl FnMut(&'a Paragraph)) {
    for p in paragraphs {
        f(p);
        for c in &p.controls {
            match &c.kind {
                ControlKind::Table(t) => t.cells.iter().for_each(|c| walk(&c.paragraphs, f)),
                ControlKind::TextBox(b) => b.bodies.iter().for_each(|b| walk(b, f)),
                _ => {}
            }
        }
    }
}

fn collect<'a, T>(doc: &'a IrDocument, pick: impl Fn(&'a Paragraph, &'a ControlKind) -> Option<T>) -> Vec<T> {
    let mut out = Vec::new();
    for s in &doc.sections {
        walk(&s.paragraphs, &mut |p| {
            out.extend(p.controls.iter().filter_map(|c| pick(p, &c.kind)))
        });
    }
    out
}

/// Every equation with the text of the paragraph it sits in; the
/// U+FFFC there is its place in the sentence.
fn equations(doc: &IrDocument) -> Vec<(String, EquationControl)> {
    collect(doc, |p, k| match k {
        ControlKind::Equation(e) => Some((p.text.clone(), e.clone())),
        _ => None,
    })
}

fn text_boxes(doc: &IrDocument) -> Vec<TextBoxControl> {
    collect(doc, |_, k| match k {
        ControlKind::TextBox(b) => Some(b.clone()),
        _ => None,
    })
}

fn box_texts(doc: &IrDocument) -> Vec<String> {
    text_boxes(doc)
        .iter()
        .flat_map(|b| b.bodies.iter().flatten().map(|p| p.text.clone()))
        .collect()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut archive = HwpxArchive::new(bytes.to_vec()).expect("zip");
    String::from_utf8(archive.read_part(name).expect("part")).unwrap()
}

#[test]
fn every_section_is_listed_in_the_package() {
    let doc = load("rnd-agreement.hwp");
    assert_eq!(doc.sections.len(), 3);
    for editable in [false, true] {
        let bytes = restore_bytes(&to_llm(&doc, editable));
        let hpf = part(&bytes, "Contents/content.hpf");
        for i in 0..3 {
            assert_eq!(hpf.matches(&format!("href=\"Contents/section{i}.xml\"")).count(), 1);
            assert_eq!(hpf.matches(&format!("idref=\"section{i}\"")).count(), 1);
        }
        assert!(part(&bytes, "Contents/header.xml").contains("secCnt=\"3\""));
    }
}

#[test]
fn package_version_matches_the_header() {
    // Margins inside an `HwpUnitChar` switch are read by this stamp;
    // without it rhwp halves them.
    let attr = |xml: &str, tag: &str, name: &str| -> String {
        let tag = &xml[xml.find(tag).expect("tag")..];
        let at = tag.find(&format!(" {name}=\"")).expect("attribute") + name.len() + 3;
        tag[at..].split('"').next().unwrap().to_string()
    };
    // HWP source: our own stamp. HWPX source: the one it came with.
    for (name, version) in [("rnd-agreement.hwp", "1.4"), ("math.hwpx", "1.5")] {
        for editable in [false, true] {
            let bytes = restore_bytes(&to_llm(&load(name), editable));
            let stamp = attr(&part(&bytes, "version.xml"), "<hv:HCFVersion", "xmlVersion");
            let header = attr(&part(&bytes, "Contents/header.xml"), "<hh:head ", "version");
            assert_eq!((stamp.as_str(), header.as_str()), (version, version), "{name}");
        }
    }
}

#[test]
fn equations_read_the_same_from_both_formats() {
    let (x, h) = (equations(&load("math.hwpx")), equations(&load("math-by-rhwp.hwp")));
    assert_eq!(x.len(), 5);
    assert_eq!(x[0].1.script, "int _{0} ^{1} x ^{2} dx = 1 over 3");
    assert_eq!(x[0].0, "1. 정적분  \u{FFFC}");
    // HWP5 also stores size units and the numbering category in the
    // placement word (bits 15-20, 26-28); HWPX spells those elsewhere.
    let fields = |v: &[(String, EquationControl)]| -> Vec<EquationControl> {
        v.iter()
            .map(|(_, e)| {
                let mut e = e.clone();
                e.layout.as_mut().unwrap().attribute &= 0x03E0_7FFF;
                e
            })
            .collect()
    };
    assert_eq!(fields(&x), fields(&h));
}

#[test]
fn equations_survive_both_restore_modes() {
    for name in ["math.hwpx", "math-by-rhwp.hwp"] {
        let doc = load(name);
        for editable in [false, true] {
            let back = equations(&restore(&to_llm(&doc, editable)));
            let was: Vec<_> = equations(&load("math.hwpx"));
            assert_eq!(back, was, "{name}, editable={editable}");
        }
    }
}

#[test]
fn human_markdown_writes_equations_into_the_sentence() {
    for name in ["math.hwpx", "math-by-rhwp.hwp"] {
        let md = to_markdown(&load(name));
        assert!(
            md.contains(r"1. 정적분 $\int_{0}^{1} x^{2} \mathit{dx} = \frac{1}{3}$"),
            "{md}"
        );
        assert!(md.contains(r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}"), "{md}");
        assert!(md.contains(r"\lim_{x \rightarrow 0}"), "{md}");
    }
}

#[test]
fn a_script_edit_reaches_the_file_in_archive_mode() {
    // SECTION_BYTES replay must notice that the script changed.
    let md = to_llm(&load("math.hwpx"), false);
    let edited = md.replacen("SCRIPT: int _{0} ^{1}", "SCRIPT: int _{0} ^{9}", 1);
    assert_ne!(md, edited);
    let back = equations(&restore(&edited));
    assert_eq!(back.len(), 5);
    assert!(back[0].1.script.starts_with("int _{0} ^{9}"));
}

#[test]
fn text_edit_around_an_equation_moves_it_along() {
    let md = to_llm(&load("math.hwpx"), true);
    let edited = md.replacen("1. 정적분  \u{FFFC}", "1. 값 \u{FFFC} 을 구하라", 1);
    let back = equations(&restore(&edited));
    assert_eq!(back[0].0, "1. 값 \u{FFFC} 을 구하라");
    // The mark itself edited away: the equation goes last, not lost.
    let edited = md.replacen("1. 정적분  \u{FFFC}", "1. 정적분", 1);
    let back = equations(&restore(&edited));
    assert_eq!((back.len(), back[0].0.as_str()), (5, "1. 정적분\u{FFFC}"));
}

#[test]
fn an_export_from_before_equation_records_still_replays() {
    // Older files have the frozen section but no EQUATION records.
    // That must not read as "someone deleted every equation".
    let doc = load("math.hwpx");
    let old: String = to_llm(&doc, false)
        .lines()
        .filter(|l| !["EQUATION[", "SCRIPT:", "LATEX:"].iter().any(|k| l.starts_with(k)))
        .map(|l| l.replace(",objects=5", "").replace('\u{FFFC}', "") + "\n")
        .collect();
    assert!(!old.contains("objects="));
    assert_eq!(equations(&restore(&old)).len(), 5);
}

#[test]
fn text_box_shows_in_markdown_and_survives_restore() {
    let doc = load("litigation-power-of-attorney.hwp");
    assert_eq!(box_texts(&doc), ["직인"]);
    assert!(to_markdown(&doc).contains("직인"));
    for editable in [false, true] {
        let back = restore(&to_llm(&doc, editable));
        assert_eq!(box_texts(&back), ["직인"], "editable={editable}");
        // Shape, border and placement come back as described.
        assert_eq!(text_boxes(&back)[0].shell, text_boxes(&doc)[0].shell);
    }
    let shell = &text_boxes(&doc)[0].shell;
    assert!(shell[0].contains(r##"<hp:lineShape color="#FF0000" width="141" style="SOLID""##));
    assert!(shell[0].contains(r#"<hp:curSz width="4981" height="4602"/>"#));
    assert!(shell[1].contains(r#"vertOffset="434" horzOffset="38157""#));
}

#[test]
fn text_box_edit_reaches_the_file() {
    let md = to_llm(&load("litigation-power-of-attorney.hwp"), true);
    let back = restore(&md.replacen("]: 직인", "]: 서명", 1));
    assert_eq!(box_texts(&back), ["서명"]);
}

#[test]
fn hwp_rewrite_keeps_and_updates_both_objects() {
    // Without the cached stream the writer rebuilds the record tree.
    let mut doc = load("litigation-power-of-attorney.hwp");
    doc.sections[0].stream_bytes = None;
    fn edit(paragraphs: &mut [Paragraph]) {
        for p in paragraphs {
            for c in &mut p.controls {
                match &mut c.kind {
                    ControlKind::Table(t) => t.cells.iter_mut().for_each(|c| edit(&mut c.paragraphs)),
                    ControlKind::TextBox(b) => b.bodies[0][0].text = "서명".into(),
                    ControlKind::Equation(e) => e.script = e.script.replace("over 3", "over 4"),
                    _ => {}
                }
            }
        }
    }
    let same = HwpReader.read(&HwpWriter::default().write(&doc).unwrap()).unwrap();
    assert_eq!(same.sections[0].paragraphs, doc.sections[0].paragraphs);
    edit(&mut doc.sections[0].paragraphs);
    let back = HwpReader.read(&HwpWriter::default().write(&doc).unwrap()).unwrap();
    assert_eq!(box_texts(&back), ["서명"]);

    let mut doc = load("math-by-rhwp.hwp");
    doc.sections[0].stream_bytes = None;
    edit(&mut doc.sections[0].paragraphs);
    let back = equations(&HwpReader.read(&HwpWriter::default().write(&doc).unwrap()).unwrap());
    assert_eq!(back.len(), 5);
    assert_eq!(back[0].1.script, "int _{0} ^{1} x ^{2} dx = 1 over 4");
}

/// A one-section HWPX around the given paragraph content.
fn hwpx_with(run: &str) -> IrDocument {
    let mut doc = from_markdown("x").unwrap();
    bundle_default_skeleton(&mut doc);
    let bytes = HwpxWriter.write(&doc).unwrap();
    let xml = part(&bytes, "Contents/section0.xml");
    let xml = xml.replacen("<hp:t>x</hp:t>", run, 1);
    let mut doc = HwpxReader.read(&bytes).unwrap();
    doc.sections[0] = hwp_transpiler_codec::hwpx::section_xml::parse_section_xml(xml.as_bytes()).unwrap();
    doc
}

fn sub_list(text: &str) -> String {
    format!(r#"<hp:subList id="" vertAlign="TOP"><hp:p id="0" paraPrIDRef="0" styleIDRef="0"><hp:run charPrIDRef="0">{text}</hp:run></hp:p></hp:subList>"#)
}

#[test]
fn grouped_boxes_with_nested_content_keep_their_shape() {
    let equation = r#"<hp:equation zOrder="3" font="HancomEQN" baseUnit="1000"><hp:script>a &lt; b &amp; c</hp:script></hp:equation>"#;
    let table = format!(
        r#"<hp:tbl rowCnt="1" colCnt="1"><hp:tr><hp:tc>{}<hp:cellAddr colAddr="0" rowAddr="0"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="100" height="100"/></hp:tc></hp:tr></hp:tbl>"#,
        sub_list("<hp:t>칸</hp:t>")
    );
    let run = format!(
        concat!(
            r#"<hp:t>앞</hp:t><hp:container id="7" note="a &amp; b"><hp:rect id="1"><hp:drawText name="">{}</hp:drawText></hp:rect>"#,
            r#"<hp:line id="2"/><hp:ellipse id="3"><hp:drawText name="">{}</hp:drawText></hp:ellipse></hp:container><hp:t>뒤</hp:t>"#,
        ),
        sub_list(&format!("<hp:t>하나</hp:t>{equation}")),
        sub_list(&table),
    );
    let doc = hwpx_with(&run);
    let was = text_boxes(&doc);
    assert_eq!(was[0].bodies.len(), 2);
    assert!(was[0].shell[0].starts_with(r#"<hp:container id="7" note="a &amp; b"><hp:rect id="1">"#));

    let back = restore(&to_llm(&doc, true));
    let now = text_boxes(&back);
    assert_eq!(now[0].shell, was[0].shell);
    let mut texts = Vec::new();
    walk(&back.sections[0].paragraphs, &mut |p| texts.push(p.text.clone()));
    assert!(texts.contains(&"앞\u{FFFC}뒤".to_string()), "{texts:?}");
    assert!(texts.contains(&"하나\u{FFFC}".to_string()), "{texts:?}");
    assert!(texts.contains(&"칸".to_string()), "{texts:?}");
    assert_eq!(equations(&back)[0].1.script, "a < b & c");
    let human = to_markdown(&doc);
    for s in ["앞뒤", "하나$a < b & c$", "칸"] {
        assert!(human.contains(s), "missing {s} in {human}");
    }
}

#[test]
fn hand_written_box_without_a_shell_gets_a_plain_one() {
    let md = "SECTION[id=sec-0]\n\nPARAGRAPH[id=p]\nTEXT: 본문\n\nTEXTBOX[id=b]\nTEXT[p]: 상자 글\nEND TEXTBOX[b]\n";
    let back = restore(md);
    assert_eq!(box_texts(&back), ["상자 글"]);
    assert_eq!(text_boxes(&back)[0].bodies.len(), 1);
}

#[test]
fn negative_offsets_are_written_unsigned() {
    // The note table starts 300 left of its cell (≈1 mm).
    let doc = load("employment-certificate.hwp");
    let offsets = |doc: &IrDocument| -> Vec<i32> {
        collect(doc, |_, k| match k {
            ControlKind::Table(t) => t.layout.map(|l| l.horz_offset),
            _ => None,
        })
    };
    assert!(offsets(&doc).contains(&-300));
    let md = to_llm(&doc, true);
    assert!(section_xml(&md).contains(r#"horzOffset="4294966996""#));
    assert_eq!(offsets(&restore(&md)), offsets(&doc));
}

fn section_xml(md: &str) -> String {
    part(&restore_bytes(md), "Contents/section0.xml")
}

/// Text of `<hp:p>`s around each `needle`, nested ones included.
fn enclosing_paragraph<'a>(xml: &'a str, needle: &str) -> &'a str {
    let at = xml.find(needle).unwrap_or_else(|| panic!("{needle} not found"));
    let mut open = Vec::new();
    let mut i = 0;
    while i < at {
        let rest = &xml[i..];
        if rest.starts_with("<hp:p ") {
            open.push(i);
        } else if rest.starts_with("</hp:p>") {
            open.pop();
        }
        i += rest[1..].find('<').map_or(rest.len(), |n| n + 1);
    }
    let start = *open.last().expect("inside a paragraph");
    &xml[start..]
}

#[test]
fn a_table_stays_in_the_line_it_is_anchored_in() {
    // The seal box floats from the line holding the date. In a line of
    // its own below, it and all that follows sat about 7 mm lower.
    let date = "년     월     일";
    let doc = load("employment-certificate.hwp");
    for editable in [false, true] {
        let md = to_llm(&doc, editable);
        // This one, and one with blanks after it.
        assert_eq!(md.matches(",inline=1,").count(), 2);
        let xml = section_xml(&md);
        let p = enclosing_paragraph(&xml, date);
        let table = p.find("<hp:tbl").expect("table in the paragraph");
        assert!(table < p.find("임용권자").unwrap());
        assert!(p.find("임용권자").unwrap() < p.find(date).unwrap());

        // The same from HWPX, and after an edit to that very line.
        let again = to_llm(&restore(&md), editable);
        assert_eq!(again.matches(",inline=1,").count(), 2);
        let edited = section_xml(&again.replace(date, "2027년 1월 4일"));
        assert!(enclosing_paragraph(&edited, "2027년 1월 4일").contains("임용권자"));
    }
    // Without the attribute, as in older exports, a table still gets a
    // paragraph of its own.
    let old = to_llm(&doc, true).replace(",inline=1,", ",").replace('\u{FFFC}', "");
    let xml = section_xml(&old);
    let p = enclosing_paragraph(&xml, date);
    assert!(p.find("</hp:p>").unwrap() < p.find("임용권자").unwrap());
}

#[test]
fn cells_keep_their_own_margin() {
    // Rows 3-7 of the budget table start with a 509 wide cell. Its own
    // margins are 113; under the table's 510 Hangul widened the column
    // and pushed the right edge off the paper.
    let doc = load("rnd-agreement.hwp");
    for editable in [false, true] {
        let md = to_llm(&doc, editable);
        for md in [md.clone(), to_llm(&restore(&md), editable)] {
            let xml = section_xml(&md);
            let end = xml.find(r#"<hp:cellSz width="509" height="6825"/>"#).expect("cell");
            let cell = &xml[xml[..end].rfind("<hp:tc ").unwrap()..];
            assert!(cell[..cell.find('>').unwrap()].contains(r#"hasMargin="1""#));
            assert!(cell[cell.find("<hp:cellMargin").unwrap()..]
                .starts_with(r#"<hp:cellMargin left="113" right="113" top="141" bottom="141"/>"#));
            // Not every cell: the rest follow their table.
            assert!(xml.contains(r#"hasMargin="0""#));
        }
    }
}

const TWO_COLUMNS: &str = r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="2" sameSz="1" sameGap="2268"/></hp:ctrl>"#;

#[test]
fn columns_survive() {
    let doc = load("news.hwp");
    for editable in [false, true] {
        let md = to_llm(&doc, editable);
        for md in [md.clone(), to_llm(&restore(&md), editable)] {
            let xml = section_xml(&md);
            assert_eq!(xml.matches("<hp:colPr").count(), 1);
            assert!(xml.contains(&format!("</hp:secPr>{TWO_COLUMNS}")));
            assert_eq!(xml.matches(r#"columnBreak="1""#).count(), 1);
            assert!(enclosing_paragraph(&xml, "단 나눔과 읽는 차례")
                .starts_with(r#"<hp:p id="8" "#));
            let p = enclosing_paragraph(&xml, "단 나눔과 읽는 차례");
            assert!(p[..p.find('>').unwrap()].contains(r#"columnBreak="1""#));
        }
    }
}

#[test]
fn a_layout_change_mid_section_survives() {
    // One column on top, two from the second article on.
    let heading = "단 나눔과 읽는 차례";
    let single = TWO_COLUMNS.replace(r#"colCount="2""#, r#"colCount="1""#).replace("2268", "0");
    let mut doc = load("news.hwp");
    let xml = section_xml(&to_llm(&doc, true));
    let xml = xml.replacen(TWO_COLUMNS, &single, 1);
    let p = xml.len() - enclosing_paragraph(&xml, heading).len();
    let run = p + xml[p..].find("<hp:run").unwrap();
    let xml = format!("{}<hp:run charPrIDRef=\"0\">{TWO_COLUMNS}</hp:run>{}", &xml[..run], &xml[run..]);
    let xml = xml.replace(r#"columnBreak="1""#, r#"columnBreak="0""#);
    doc.sections[0] = hwp_transpiler_codec::hwpx::section_xml::parse_section_xml(xml.as_bytes()).unwrap();

    let md = to_llm(&doc, true);
    assert_eq!(md.matches(",col_def=0810dc08").count(), 1);
    let back = section_xml(&md);
    assert!(back.contains(&format!("</hp:secPr>{single}")));
    assert_eq!(back.matches("<hp:colPr").count(), 2);
    let p = enclosing_paragraph(&back, heading);
    assert!(p[..p.find(heading).unwrap()].contains(TWO_COLUMNS));
}

#[test]
fn a_second_column_is_not_a_second_page() {
    let doc = load("news.hwp");
    let pages = hwp_transpiler_codec::export::pages::page_map(&doc).expect("layout");
    assert_eq!(pages.total, 1);
}
