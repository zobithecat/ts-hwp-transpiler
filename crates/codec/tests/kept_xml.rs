//! What a HWPX paragraph holds besides text must come back when its
//! section is rebuilt from the Markdown, not only when the section is
//! replayed as it was: captions, picture frames, fields, breaks, styles.
//! The documents are made up here.

use hwp_transpiler_codec::export::markdown::{
    to_markdown_export, AssetMode, LlmOptions, MdOptions,
};
use hwp_transpiler_codec::hwpx::skeleton::bundle_default_skeleton;
use hwp_transpiler_codec::hwpx::zip_reader::HwpxArchive;
use hwp_transpiler_codec::hwpx::zip_writer::HwpxArchiveWriter;
use hwp_transpiler_codec::hwpx::{HwpxReader, HwpxWriter};
use hwp_transpiler_codec::import::markdown::from_markdown;
use hwp_transpiler_core::ir::{ControlKind, IrDocument, PictureControl, Reader, Writer};

const SECTION: &str = "Contents/section0.xml";
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn archive_of(doc: &IrDocument) -> HwpxArchive {
    HwpxArchive::new(HwpxWriter.write(doc).expect("write")).expect("zip")
}

fn import(md: &str) -> IrDocument {
    let mut doc = from_markdown(md).expect("import");
    bundle_default_skeleton(&mut doc);
    doc
}

/// The section `md` turns into.
fn restore(md: &str) -> String {
    String::from_utf8(archive_of(&import(md)).read_part(SECTION).expect("section")).unwrap()
}

/// A document of these paragraphs, with one image to refer to.
fn document(paragraphs: &str) -> (String, IrDocument) {
    let base = import(&format!("문단\n\n![](data:image/png;base64,{PIXEL})\n"));
    let mut parts = archive_of(&base);
    let section = String::from_utf8(parts.read_part(SECTION).unwrap()).unwrap();
    let root = section.find("<hp:p ").unwrap();
    let prolog = &section[section.find("<hp:secPr").unwrap()..];
    let prolog = &prolog[..prolog.find("</hp:secPr>").unwrap() + "</hp:secPr>".len()];
    let section = format!(
        "{}{}{}</hs:sec>",
        &section[..root],
        p("", &format!("{prolog}<hp:t>처음</hp:t>")),
        paragraphs
    );
    let mut out = HwpxArchiveWriter::new();
    out.write_mimetype("application/hwp+zip").unwrap();
    for name in parts.entry_names().into_iter().filter(|n| n != "mimetype") {
        let bytes = parts.read_part(&name).unwrap();
        out.add_part(&name, if name == SECTION { section.as_bytes() } else { &bytes }).unwrap();
    }
    let doc = HwpxReader.read(&out.finish().unwrap()).expect("read");
    (section, doc)
}

fn p(attrs: &str, run: &str) -> String {
    let mut all = String::from("<hp:p id=\"0\"");
    for (name, default) in [
        ("paraPrIDRef", "0"),
        ("styleIDRef", "0"),
        ("pageBreak", "0"),
        ("columnBreak", "0"),
        ("merged", "0"),
    ] {
        let given = attrs.split(' ').find_map(|a| a.strip_prefix(name)?.strip_prefix('='));
        all.push_str(&format!(" {name}=\"{}\"", given.unwrap_or(default)));
    }
    format!("{all}><hp:run charPrIDRef=\"0\">{run}</hp:run></hp:p>")
}

const CAPTION_OPEN: &str = concat!(
    r#"<hp:caption side="BOTTOM" fullSz="0" width="8504" gap="850" lastWidth="20000">"#,
    r#"<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP">"#,
);
const NUMBER: &str = concat!(
    r#"<hp:ctrl><hp:autoNum num="7" numType="PICTURE"><hp:autoNumFormat type="DIGIT" userChar="" "#,
    r#"prefixChar="" suffixChar="" supscript="0"/></hp:autoNum></hp:ctrl>"#,
);

/// A picture cropped and scaled the way Hangul stores it. 20001 is no
/// whole number of millimetres.
fn picture(caption: &str) -> String {
    let caption = if caption.is_empty() {
        String::new()
    } else {
        format!("{CAPTION_OPEN}{caption}</hp:subList></hp:caption>")
    };
    format!(
        concat!(
            r#"<hp:pic id="11" zOrder="3" numberingType="PICTURE" textWrap="TOP_AND_BOTTOM" instid="12" reverse="0">"#,
            r#"<hp:offset x="0" y="0"/><hp:orgSz width="80000" height="40000"/>"#,
            r#"<hp:curSz width="20001" height="10003"/><hp:flip horizontal="0" vertical="0"/>"#,
            r#"<hp:rotationInfo angle="0" centerX="10000" centerY="5001" rotateimage="1"/>"#,
            r#"<hp:renderingInfo><hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>"#,
            r#"<hc:scaMatrix e1="0.250013" e2="0" e3="0" e4="0" e5="0.250075" e6="0"/></hp:renderingInfo>"#,
            r#"<hc:img binaryItemIDRef="image1" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/>"#,
            r#"<hp:imgClip left="100" right="70000" top="200" bottom="30000"/>"#,
            r#"<hp:sz width="20001" widthRelTo="ABSOLUTE" height="10003" heightRelTo="ABSOLUTE" protect="0"/>"#,
            r#"<hp:pos treatAsChar="1" vertOffset="0" horzOffset="0"/>"#,
            r#"<hp:outMargin left="0" right="0" top="0" bottom="0"/>{}"#,
            r#"<hp:shapeComment>설명</hp:shapeComment></hp:pic>"#,
        ),
        caption
    )
}

fn field(id: u32, text: &str) -> String {
    format!(
        concat!(
            r#"<hp:ctrl><hp:fieldBegin id="{0}" type="FORMULA" name="" editable="1" dirty="0">"#,
            r#"<hp:parameters cnt="1" name=""><hp:stringParam name="Command">=SUM(A1:A2)</hp:stringParam>"#,
            r#"</hp:parameters></hp:fieldBegin></hp:ctrl><hp:t>{1}</hp:t>"#,
            r#"<hp:ctrl><hp:fieldEnd beginIDRef="{0}" fieldid="9"/></hp:ctrl>"#,
        ),
        id, text
    )
}

fn table(cell: &str) -> String {
    format!(
        concat!(
            r#"<hp:tbl id="5" zOrder="1" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" pageBreak="CELL" "#,
            r#"repeatHeader="1" rowCnt="1" colCnt="1" cellSpacing="0" borderFillIDRef="1" noAdjust="1">"#,
            r#"<hp:sz width="30000" widthRelTo="ABSOLUTE" height="2000" heightRelTo="ABSOLUTE" protect="0"/>"#,
            r#"<hp:pos treatAsChar="1" vertOffset="0" horzOffset="0"/>"#,
            r#"<hp:outMargin left="0" right="0" top="0" bottom="0"/>"#,
            r#"<hp:caption side="TOP" fullSz="0" width="8504" gap="850" lastWidth="30000"><hp:subList id="">"#,
            r#"<hp:p id="0"><hp:run charPrIDRef="0"><hp:t>표 제목</hp:t></hp:run></hp:p></hp:subList></hp:caption>"#,
            r#"<hp:inMargin left="0" right="0" top="0" bottom="0"/>"#,
            r#"<hp:tr><hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="1">"#,
            r#"<hp:subList id="" vertAlign="CENTER">{}</hp:subList><hp:cellAddr colAddr="0" rowAddr="0"/>"#,
            r#"<hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="30000" height="2000"/>"#,
            r#"<hp:cellMargin left="4294967295" right="4294967295" top="141" bottom="141"/></hp:tc></hp:tr>"#,
            r#"<hp:label topmargin="1" leftmargin="2"/></hp:tbl>"#,
        ),
        cell
    )
}

fn export(doc: &IrDocument, editable: bool, assets: bool) -> (String, String) {
    let opts = MdOptions {
        llm: Some(LlmOptions::default()),
        asset_mode: if assets { AssetMode::Split } else { AssetMode::None },
        skip_section_bytes: editable,
        ..MdOptions::default()
    };
    let out = to_markdown_export(doc, &opts);
    (out.main, out.assets.unwrap_or_default())
}

/// Exported for editing, changed by `edit`, and rebuilt.
fn rebuilt(doc: &IrDocument, edit: impl Fn(&str) -> String) -> String {
    let (main, assets) = export(doc, true, true);
    restore(&format!("{}\n\n{assets}", edit(&main)))
}

fn same(md: &str) -> String {
    md.to_string()
}

#[track_caller]
fn assert_in(xml: &str, piece: &str) {
    assert!(xml.contains(piece), "missing {piece}\nin {xml}");
}

#[test]
fn a_picture_keeps_its_frame_and_caption() {
    let caption = p("", &format!("<hp:t>그림 </hp:t>{NUMBER}<hp:t>. 제목</hp:t>"));
    let (_, doc) = document(&p("", &format!("<hp:t>앞</hp:t>{}<hp:t>뒤</hp:t>", picture(&caption))));
    let xml = rebuilt(&doc, same);
    let frame = picture("@@");
    let (before, after) = frame.split_once("@@").unwrap();
    assert_in(&xml, &format!("<hp:t>앞</hp:t>{before}<hp:p "));
    assert_in(&xml, &format!("<hp:t>그림 </hp:t>{NUMBER}<hp:t>. 제목</hp:t></hp:run></hp:p>{after}<hp:t>뒤"));

    let (md, _) = export(&doc, true, true);
    assert_in(&md, ",body=1,number=7]\n");
    assert_in(&rebuilt(&doc, |md| md.replace(". 제목", ". 새 제목")), "<hp:t>. 새 제목</hp:t>");
}

#[test]
fn a_caption_edit_reaches_a_replayed_section() {
    let (section, doc) = document(&p("", &picture(&p("", "<hp:t>제목</hp:t>"))));
    let (main, assets) = export(&doc, false, true);
    assert_eq!(restore(&format!("{main}\n\n{assets}")), section);
    let edited = restore(&format!("{}\n\n{assets}", main.replace(": 제목", ": 바꿈")));
    assert_in(&edited, "<hp:t>바꿈</hp:t>");
    assert!(!edited.contains("<hp:t>제목</hp:t>"));
}

#[test]
fn an_edited_picture_size_wins_over_the_frame() {
    let (_, doc) = document(&p("", &picture("")));
    // 71 mm wide as exported; the height stays the exact one.
    let xml = rebuilt(&doc, |md| {
        assert_in(md, "width_mm=71,");
        md.replace("width_mm=71,", "width_mm=142,")
    });
    assert_in(&xml, r#"<hp:curSz width="40252" height="10003"/>"#);
    assert_in(&xml, r#"<hp:sz width="40252" widthRelTo="ABSOLUTE" height="10003""#);
    assert_in(&xml, r#"e5="0.250075""#);
    assert_in(&xml, r#"<hp:imgClip left="100" right="70000" top="200" bottom="30000"/>"#);
}

#[test]
fn a_caption_without_a_frame_gets_a_plain_one() {
    let (_, mut doc) = document(&p("", &picture(&p("", "<hp:t>제목</hp:t>"))));
    let picture = doc.sections[0].paragraphs[1].controls.iter_mut().find_map(|c| match &mut c.kind {
        ControlKind::Picture(p) => Some(p),
        _ => None,
    });
    let picture: &mut PictureControl = picture.expect("picture");
    picture.shell.clear();
    let xml = rebuilt(&doc, same);
    let at = |needle: &str| xml.find(needle).unwrap_or_else(|| panic!("{needle}"));
    assert!(at("<hp:pic ") < at("<hp:caption "));
    assert!(at("<hp:caption ") < at("<hp:t>제목</hp:t>"));
    assert!(at("<hp:t>제목</hp:t>") < at("</hp:subList></hp:caption>"));
    assert!(at("</hp:subList></hp:caption>") < at("</hp:pic>"));
}

#[test]
fn fields_stay_around_their_text() {
    let (_, doc) = document(&p("", &format!("<hp:t>합계 </hp:t>{}<hp:t>원</hp:t>", field(1, "30"))));
    assert_in(&rebuilt(&doc, same), &format!("<hp:t>합계 </hp:t>{}<hp:t>원</hp:t>", field(1, "30")));

    // At the end of the text it closes after whatever the text becomes.
    let (_, doc) = document(&p("", &field(1, "30")));
    let edited = rebuilt(&doc, |md| md.replace("TEXT: 30", "TEXT: 12345"));
    assert_in(&edited, &field(1, "12345"));
}

#[test]
fn half_a_field_is_dropped() {
    let (_, doc) = document(&format!(
        "{}{}",
        p("", &field(1, "30").replace("<hp:ctrl><hp:fieldEnd", "</hp:run><hp:run charPrIDRef=\"0\"><hp:ctrl><hp:fieldEnd")),
        p("", &field(2, "40")),
    ));
    let xml = rebuilt(&doc, |md| {
        // Lose the closing part of the first field only.
        let at = md.find("ctrls=0:").unwrap();
        let end = at + md[at..].find('|').unwrap();
        let close = end + md[end..].find([',', ']']).unwrap();
        format!("{}{}", &md[..end], &md[close..])
    });
    assert_eq!(xml.matches("<hp:fieldBegin ").count(), 1);
    assert_eq!(xml.matches("<hp:fieldEnd ").count(), 1);
    assert_in(&xml, "<hp:t>30</hp:t>");
    assert_in(&xml, &field(2, "40"));
}

#[test]
fn cell_paragraphs_keep_break_style_and_shape() {
    let cell = format!(
        "{}{}{}",
        p("paraPrIDRef=1 styleIDRef=2 pageBreak=1", "<hp:t>새 쪽</hp:t>"),
        p("paraPrIDRef=3 styleIDRef=1", &picture("")),
        p("", "<hp:t><hp:lineBreak/></hp:t>"),
    );
    let (_, doc) = document(&p("styleIDRef=1", &table(&cell)));
    let xml = rebuilt(&doc, same);
    assert_in(&xml, r#"paraPrIDRef="1" styleIDRef="2" pageBreak="1""#);
    assert_in(&xml, r#"paraPrIDRef="3" styleIDRef="1" pageBreak="0""#);
    assert_in(&xml, "<hp:lineBreak/>");
}

#[test]
fn a_table_keeps_what_the_format_has_no_record_for() {
    let (_, doc) = document(&p("", &table(&p("", "<hp:t>칸</hp:t>"))));
    let xml = rebuilt(&doc, same);
    assert_in(&xml, r#"noAdjust="1""#);
    assert_in(&xml, "<hp:t>표 제목</hp:t></hp:run></hp:p></hp:subList></hp:caption><hp:inMargin left=\"0\" right=\"0\"");
    assert_in(&xml, r#"<hp:cellMargin left="4294967295" right="4294967295" top="141" bottom="141"/>"#);
    assert_in(&xml, r#"</hp:tr><hp:label topmargin="1" leftmargin="2"/></hp:tbl>"#);
}

#[test]
fn boxed_digits_are_no_edit() {
    let (section, doc) = document(&p("", "<hp:t>\u{F02B1} 항목</hp:t>"));
    let (main, assets) = export(&doc, false, true);
    assert_in(&main, ",glyphs=raw");
    assert_eq!(restore(&format!("{main}\n\n{assets}")), section);
    // As exported before: the digit translated, nothing said about it.
    let old = main.replace(",glyphs=raw", "").replace('\u{F02B1}', "①");
    assert_eq!(restore(&format!("{old}\n\n{assets}")), section);
    let edited = main.replace("항목", "내용");
    assert_in(&restore(&format!("{edited}\n\n{assets}")), "<hp:t>\u{F02B1} 내용</hp:t>");
}

/// A picture in the body, one in a table cell, a field and a caption.
fn with_pictures() -> (String, IrDocument) {
    let caption = p("", &format!("<hp:t>그림 </hp:t>{NUMBER}<hp:t>. 제목</hp:t>"));
    let cell = p("", &picture(""));
    document(&[p("", &picture(&caption)), p("", &table(&cell)), p("", &field(1, "30"))].concat())
}

fn without_objects(xml: &str) -> String {
    let mut out = xml.to_string();
    for tag in ["pic", "rect"] {
        while let Some(at) = out.find(&format!("<hp:{tag} ")) {
            let close = format!("</hp:{tag}>");
            let end = at + out[at..].find(&close).unwrap() + close.len();
            out.replace_range(at..end, "#");
        }
    }
    out
}

#[test]
fn an_export_without_images_loses_nothing_else() {
    let (section, doc) = with_pictures();
    for editable in [false, true] {
        let (main, assets) = export(&doc, editable, false);
        assert!(assets.is_empty(), "one file");
        assert!(!main.contains("ASSET[") && !main.contains(PIXEL));

        let mut parts = archive_of(&import(&main));
        assert!(!parts.entry_names().iter().any(|n| n.starts_with("BinData/")));
        let mut part = |name: &str| String::from_utf8(parts.read_part(name).unwrap()).unwrap();
        assert!(!part("Contents/content.hpf").contains("BinData/"));
        let xml = part(SECTION);
        assert!(!xml.contains("<hp:pic ") && !xml.contains("binaryItemIDRef"));
        assert_eq!(xml.matches("<hp:rect ").count(), 2);
        assert_in(&xml, "<hp:fieldBegin ");
        assert_in(&xml, "<hp:caption ");

        let with_images = if editable { rebuilt(&doc, same) } else { section.clone() };
        assert_eq!(without_objects(&xml), without_objects(&with_images));
        let mut images = archive_of(&doc);
        assert_eq!(part("Contents/header.xml").into_bytes(), images.read_part("Contents/header.xml").unwrap());
    }
}

#[test]
fn an_export_with_images_puts_them_back() {
    let (section, doc) = with_pictures();
    let (main, assets) = export(&doc, false, true);
    let mut parts = archive_of(&import(&format!("{main}\n\n{assets}")));
    assert_eq!(String::from_utf8(parts.read_part(SECTION).unwrap()).unwrap(), section);
    let mut source = archive_of(&doc);
    let sorted = |mut names: Vec<String>| { names.sort(); names };
    let names = sorted(source.entry_names());
    assert_eq!(sorted(parts.entry_names()), names);
    for name in names {
        assert!(parts.read_part(&name).unwrap() == source.read_part(&name).unwrap(), "{name}");
    }
}

#[test]
fn text_only_files_from_before_still_import() {
    let (_, doc) = with_pictures();
    let (main, _) = export(&doc, true, false);
    let xml = restore(main.split("<!-- hwp-transpiler: assets -->").next().unwrap());
    assert_in(&xml, "<hp:t>30</hp:t>");
    assert_in(&xml, "제목</hp:t>");
    assert!(!xml.contains("binaryItemIDRef"));
}

/// A paragraph of runs, each a character shape and what is in it.
fn runs(runs: &[(u32, &str)]) -> String {
    let all: String = runs
        .iter()
        .map(|(shape, inside)| format!(r#"<hp:run charPrIDRef="{shape}">{inside}</hp:run>"#))
        .collect();
    p("", "@@").replace(r#"<hp:run charPrIDRef="0">@@</hp:run>"#, &all)
}

/// The runs of the paragraph after the first one, which has the section's.
fn second_paragraph(xml: &str) -> &str {
    let from = xml.match_indices("<hp:p ").nth(1).unwrap().0;
    &xml[from + xml[from..].find("<hp:run ").unwrap()..xml.rfind("</hs:sec>").unwrap()]
}

const HIDE: &str = r#"<hp:ctrl><hp:pageHiding hideHeader="0" hidePageNum="1"/></hp:ctrl>"#;

#[test]
fn runs_without_text_keep_their_shape() {
    let picture = picture("");
    for body in [
        // The last one gives an empty line its height.
        runs(&[(1, HIDE), (2, "")]),
        runs(&[(1, HIDE), (2, HIDE), (1, HIDE), (3, &picture)]),
        runs(&[(1, &picture), (2, "")]),
        runs(&[(1, &format!("{picture}{picture}")), (2, "")]),
        runs(&[(1, "<hp:t>가나</hp:t>"), (2, HIDE), (1, "<hp:t>다</hp:t>"), (3, "")]),
    ] {
        let (_, doc) = document(&body);
        assert_eq!(second_paragraph(&rebuilt(&doc, same)), second_paragraph(&format!("<hp:p {body}</hs:sec>")));
        // In a table cell as well.
        let (_, doc) = document(&p("", &table(&body)));
        assert_in(&rebuilt(&doc, same), &body[body.find("<hp:run ").unwrap()..]);
    }
}

#[test]
fn the_end_of_a_paragraph_stays_its_end() {
    let (_, doc) = document(&runs(&[(1, "<hp:t>짧다</hp:t>"), (2, "")]));
    let expected = |text: &str| {
        format!(r#"<hp:run charPrIDRef="1"><hp:t>{text}</hp:t></hp:run><hp:run charPrIDRef="2"></hp:run>"#)
    };
    assert_in(&rebuilt(&doc, same), &expected("짧다"));
    assert_in(&rebuilt(&doc, |md| md.replace("짧다", "훨씬 더 길다")), &expected("훨씬 더 길다"));
}

#[test]
fn tabs_highlights_and_blanks_stay_in_the_text() {
    let tab = r#"<hp:tab width="28765" leader="3" type="2"/>"#;
    let text = format!(
        concat!(
            r##"<hp:t>목차{}1<hp:tab width="4000" leader="0" type="1"/>"##,
            r##"<hp:markpenBegin color="#FFFF00"/>강조<hp:markpenEnd/> 끝<hp:fwSpace/></hp:t>"##,
        ),
        tab,
    );
    let (_, doc) = document(&[p("", &text), p("", "<hp:t>\u{3000}</hp:t>")].concat());
    let xml = rebuilt(&doc, same);
    assert_in(&xml, &text);
    assert_in(&xml, "<hp:t>\u{3000}</hp:t>");
    // Moved by an edit, the tab is a plain one, and there is still one.
    // Marks stay on their offsets, as character shapes do.
    let edited = rebuilt(&doc, |md| md.replace("목차", "새 목차"));
    assert_in(&edited, r#"<hp:t>새 목차<hp:tab width="4000" leader="0" type="1"/><hp:markpenBegin"#);
    assert_eq!(edited.matches("<hp:tab ").count(), 2);
    assert_eq!(edited.matches("<hp:markpen").count(), 2);
}

#[test]
fn cells_keep_an_open_height_and_their_name() {
    let table = table(&p("", "<hp:t>값</hp:t>"))
        .replace(r#"<hp:tc name="""#, r#"<hp:tc name="칸이름""#)
        .replace(r#"<hp:cellSz width="30000" height="2000"/>"#, r#"<hp:cellSz width="30000" height="0"/>"#)
        .replace(r#"textWrap="TOP_AND_BOTTOM" pageBreak"#, r#"textWrap="TOP_AND_BOTTOM" lock="1" pageBreak"#);
    let (_, doc) = document(&p("", &table));
    let xml = rebuilt(&doc, same);
    assert_in(&xml, r#"<hp:tc name="칸이름""#);
    assert_in(&xml, r#"<hp:cellSz width="30000" height="0"/>"#);
    assert_in(&xml, r#" lock="1""#);
}

fn line(position: u32) -> String {
    format!(
        concat!(
            r#"<hp:linesegarray><hp:lineseg textpos="0" vertpos="{}" vertsize="1000" textheight="1000" "#,
            r#"baseline="850" spacing="600" horzpos="0" horzsize="42520" flags="393216"/></hp:linesegarray>"#,
        ),
        position
    )
}

/// A paragraph with its line at `position`.
fn laid_out(text: &str, position: u32) -> String {
    format!("{}{}</hp:p>", p("", text).strip_suffix("</hp:p>").unwrap(), line(position))
}

#[test]
fn only_edited_paragraphs_lose_their_lines() {
    let cell = [laid_out("<hp:t>칸 하나</hp:t>", 10), laid_out("<hp:t>칸 둘</hp:t>", 20)].concat();
    let body = [
        laid_out("<hp:t>가</hp:t>", 1),
        laid_out("<hp:t>같은 글</hp:t>", 2),
        laid_out("<hp:t>같은 글</hp:t>", 3),
        laid_out(&table(&cell), 4),
        laid_out("<hp:t>나</hp:t>", 5),
    ]
    .concat();
    let (_, doc) = document(&body);
    let kept = |xml: &str| -> Vec<u32> {
        [1, 2, 3, 10, 20, 4, 5].into_iter().filter(|n| xml.contains(&line(*n))).collect()
    };
    assert_eq!(kept(&rebuilt(&doc, same)), [1, 2, 3, 10, 20, 4, 5]);
    // The table's own line is as high as the table, so it goes as well.
    let edits: [(&str, &str, &[u32]); 3] = [
        (": 가\n", ": 가나다라\n", &[2, 3, 10, 20, 4, 5]),
        ("칸 하나", "칸 하나를 고침", &[1, 2, 3, 20, 5]),
        (": 나\n", ": 나\n\nPARAGRAPH[id=new]\nTEXT: 새 문단\n", &[1, 2, 3, 10, 20, 4, 5]),
    ];
    for (from, to, left) in edits {
        let edit = |md: &str| {
            assert!(md.contains(from), "{from:?} not in {md}");
            md.replacen(from, to, 1)
        };
        assert_eq!(kept(&rebuilt(&doc, edit)), left, "{to}");
        // The same for a file that has the section as it was.
        let (main, assets) = export(&doc, false, true);
        assert_eq!(kept(&restore(&format!("{}\n\n{assets}", edit(&main)))), left, "{to}");
    }
}

#[test]
fn the_edit_colour_leaves_the_header_whole() {
    use hwp_transpiler_codec::export::markdown_llm::inject_edit_color;
    const HEADER: &str = "Contents/header.xml";
    let (_, mut doc) = document(&p("", "<hp:t>글</hp:t>"));
    let shapes = doc.doc_info.char_shapes.len();
    let id = inject_edit_color(&mut doc, "#FF0000");
    assert_eq!(id as usize, shapes);
    let (main, assets) = export(&doc, true, true);
    let check = |header: &str| {
        assert_eq!(header.matches("<hh:charProperties").count(), 1);
        assert_in(header, &format!(r#"<hh:charProperties itemCnt="{}">"#, shapes + 1));
        assert_eq!(header.matches("<hh:charPr ").count(), shapes + 1);
        assert_in(header, &format!(r##"<hh:charPr id="{id}" "##));
        assert_eq!(header.matches(r##"textColor="#FF0000""##).count(), 1);
    };
    let header = |doc: &IrDocument| {
        String::from_utf8(archive_of(doc).read_part(HEADER).unwrap()).unwrap()
    };
    check(&header(&import(&format!("{main}\n\n{assets}"))));

    // Files from before had the list's opening tag in it twice.
    let own = String::from_utf8(doc.unknown_streams[HEADER].clone()).unwrap();
    let shape = format!(r#"<hh:charPr id="{id}" "#);
    let broken = own.replace(&shape, &format!(r#"<hh:charProperties itemCnt="{shapes}">{shape}"#));
    assert_ne!(own, broken);
    doc.unknown_streams.insert(HEADER.into(), broken.into_bytes());
    let (main, assets) = export(&doc, true, true);
    check(&header(&import(&format!("{main}\n\n{assets}"))));
}

#[test]
fn coloured_text_keeps_its_font() {
    use hwp_transpiler_codec::export::markdown_llm::inject_edit_color;
    let shaped = |id: u32, text: &str| {
        p("", &format!("<hp:t>{text}</hp:t>")).replace("charPrIDRef=\"0\"", &format!("charPrIDRef=\"{id}\""))
    };
    let cell = shaped(3, "칸 글");
    let (_, mut doc) = document(&[shaped(2, "큰 글"), shaped(1, "안 고친 글"), p("", &table(&cell))].concat());
    let before = doc.doc_info.char_shapes.clone();
    let mark = inject_edit_color(&mut doc, "#FF0000");
    let coloured = |doc: &IrDocument| {
        let e = to_markdown_export(
            doc,
            &MdOptions {
                asset_mode: AssetMode::Split,
                skip_section_bytes: true,
                llm: Some(LlmOptions {
                    edit_color: Some((mark, "#FF0000".into())),
                    ..LlmOptions::default()
                }),
                ..MdOptions::default()
            },
        );
        (e.main, e.assets.unwrap_or_default())
    };
    let (main, assets) = coloured(&doc);
    assert_in(&assets, "RECORD_SHAPES[");
    let mut edited = main.clone();
    for (shape, text) in [(2, "큰 글"), (3, "칸 글")] {
        let at = edited.find(text).unwrap();
        let from = edited[..at].rfind(&format!("char_shape={shape}")).unwrap();
        edited.replace_range(from..from + "char_shape=N".len(), &format!("char_shape={mark}"));
        edited = edited.replacen(text, &format!("{text} 고침"), 1);
    }
    let check = |md: &str| {
        let doc = import(md);
        let mut xml = archive_of(&doc);
        let section = String::from_utf8(xml.read_part(SECTION).unwrap()).unwrap();
        let header = String::from_utf8(xml.read_part("Contents/header.xml").unwrap()).unwrap();
        for (shape, text) in [(2usize, "큰 글 고침"), (3, "칸 글 고침")] {
            let run = &section[..section.find(&format!("<hp:t>{text}")).unwrap()];
            let id = &run[run.rfind("charPrIDRef=\"").unwrap() + 13..];
            let id: usize = id[..id.find('"').unwrap()].parse().unwrap();
            assert!(id > mark as usize);
            let mut expected = before[shape].clone();
            expected.color = 0x0000_00FF;
            assert_eq!(doc.doc_info.char_shapes[id], expected, "{text}");
            assert_eq!(header.matches(&format!("<hh:charPr id=\"{id}\" ")).count(), 1);
        }
        assert_in(&section, "<hp:run charPrIDRef=\"1\"><hp:t>안 고친 글");
        let shapes = header.matches("<hh:charPr ").count();
        assert_eq!(shapes, before.len() + 3);
        assert_in(&header, &format!("<hh:charProperties itemCnt=\"{shapes}\">"));
    };
    check(&format!("{edited}\n\n{assets}"));
    // The same with shapes from the document information, as HWP files come
    // without a header.
    doc.unknown_streams.remove("Contents/header.xml");
    let (_, assets) = coloured(&doc);
    check(&format!("{edited}\n\n{assets}"));
}

#[test]
fn section_properties_are_written_once() {
    let (_, doc) = document("");
    let xml = rebuilt(&doc, same);
    for tag in ["<hp:secPr ", "<hp:pagePr "] {
        assert_eq!(xml.matches(tag).count(), 1, "{tag}");
    }
    assert_eq!(xml.matches("<hp:footNotePr>").count(), doc.sections[0].sec_pr_xml.as_deref().unwrap_or("").matches("<hp:footNotePr>").count());
}

#[test]
fn a_paragraph_holding_only_an_object_keeps_its_lines() {
    let line = |height: u32| format!(
        concat!(
            r#"<hp:linesegarray><hp:lineseg textpos="0" vertpos="1600" vertsize="{0}" textheight="{0}" "#,
            r#"baseline="900" spacing="600" horzpos="0" horzsize="30000" flags="393216"/></hp:linesegarray>"#,
        ),
        height,
    );
    let with_line = |p: String, height: u32| p.replace("</hp:run></hp:p>", &format!("</hp:run>{}</hp:p>", line(height)));
    let cell = with_line(p("", &picture("")), 10003);
    let table = p("", &table(&cell));
    let at = table.rfind("</hp:p>").unwrap();
    let (_, mut doc) = document(&format!("{}{}{}", &table[..at], line(2017), &table[at..]));
    // As from HWP: no section to replay, yet its line positions stand.
    doc.unknown_streams.remove(SECTION);
    let (main, assets) = export(&doc, false, true);
    let xml = restore(&format!("{main}\n\n{assets}"));
    assert_in(&xml, &line(10003));
    assert_in(&xml, &line(2017));
}
