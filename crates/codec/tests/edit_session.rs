//! Editing by paragraph id, on the README's example document.

use hwp_transpiler_codec::edit::{Edit, ReadOptions, Session};
use hwp_transpiler_codec::hwpx::{HwpxReader, HwpxWriter};
use hwp_transpiler_core::ir::{ControlKind, IrDocument, Paragraph, Reader, Writer};

const PLAN: &[u8] = include_bytes!("../../../docs/examples/plan.hwpx");

fn open(color: Option<&str>) -> Session {
    Session::open(&HwpxReader.read(PLAN).unwrap(), color).unwrap()
}

fn read(s: &Session) -> String {
    s.read(&ReadOptions::default()).unwrap().text
}

/// The paragraph of the saved file with this text.
fn saved(s: &Session, text: &str) -> (IrDocument, Paragraph) {
    let file = s.save(true).unwrap();
    assert!(file.check.ok, "{:?}", file.check);
    let doc = HwpxReader.read(&file.bytes).unwrap();
    let p = doc.sections[0].paragraphs.iter().find(|p| p.text == text);
    let p = p.unwrap_or_else(|| panic!("no {text:?}")).clone();
    (doc, p)
}

#[test]
fn nothing_edited_nothing_changed() {
    let s = open(None);
    let again = Session::from_markdown(&s.markdown(), s.assets()).unwrap();
    assert_eq!(again.markdown(), s.markdown());
    let file = s.save(true).unwrap();
    assert!(file.check.ok && file.check.conversion.is_empty(), "{:?}", file.check);
    assert_eq!(s.changes(), []);
}

#[test]
fn shows_ids_and_text_only() {
    let s = open(None);
    let text = read(&s);
    assert!(text.contains("[s0-p2] 1. 연구개발의 필요성\n"), "{text}");
    assert!(text.contains("r2c0: 1 | r2c1: 온도 예측 오차 (30분) | r2c2: ±2.5 ℃"), "{text}");
    assert!(text.contains("모델링함: ⟦수식⟧\n[eqn-s0-p8-c0] 수식: C {dT}"), "{text}");
    assert!(!text.contains("char_shape"));
    assert!(text.len() * 5 < s.markdown().len());

    // In parts, from where the last one ended.
    let (mut from, mut parts, mut lines) = (None, 0, Vec::new());
    loop {
        let v = s.read(&ReadOptions { from, limit: Some(400), page: None }).unwrap();
        lines.extend(v.text.lines().filter(|l| !l.starts_with("──") && !l.ends_with("(이어서)")).map(String::from));
        parts += 1;
        from = v.next;
        if from.is_none() {
            break;
        }
    }
    let whole: Vec<&str> = text.lines().filter(|l| !l.starts_with("──")).collect();
    assert!(parts > 3);
    assert_eq!(lines, whole);

    let second = s.read(&ReadOptions { page: Some(2), ..Default::default() }).unwrap().text;
    assert!(second.starts_with("── 2쪽 ──\n[s0-p13] 4. 추진 일정\n"), "{second}");
    assert!(s.read(&ReadOptions { page: Some(9), ..Default::default() }).is_err());
    let outline = s.outline(&ReadOptions::default()).unwrap().text;
    assert!(outline.contains("[s0-p11] 3. 성능 목표\n[표 s0-p12-c0] 5행 5열: 번호 | 평가 항목"), "{outline}");
    let found = s.search("센서노드", 9);
    assert_eq!(found[0].id, "s0-p12-c0-r3c1-p0");
    assert_eq!(found[1].page, Some(2));
}

#[test]
fn only_changed_words_take_the_colour() {
    let mut s = open(Some("#FF0000"));
    let r = s
        .apply_json(
            r#"[{"op":"replace","id":"s0-p7","old":"30분 앞서 예측하고, 통신이 끊겨도 스스로","new":"60분 앞서 예측하고, 통신이 끊겨도 72시간 동안 스스로"},
                {"op":"replace","id":"s0-p16-c0-r3c3","old":"58,000","new":"98,000"}]"#,
        )
        .unwrap();
    assert_eq!((r.applied.len(), r.skipped.len()), (2, 0), "{r:?}");
    let now = "○ 온실 내부 온도를 60분 앞서 예측하고, 통신이 끊겨도 72시간 동안 스스로 제어하는 기술을 개발함";
    let (doc, p) = saved(&s, now);
    let looks: Vec<(String, bool, u32)> = p
        .char_shape_runs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let end = p.char_shape_runs.get(i + 1).map_or(usize::MAX, |n| n.start as usize);
            let shape = &doc.doc_info.char_shapes[r.char_shape_id as usize];
            let text = now.chars().take(end).skip(r.start as usize).collect();
            (text, shape.bold(), shape.color)
        })
        .collect();
    let expected = [
        ("○ 온실 내부 온도를 ", false, 0),
        ("60분", true, 0xFF),
        (" 앞서 예측", true, 0),
        ("하고, 통신이 끊겨도 ", false, 0),
        ("72시간 동안", false, 0xFF),
        (" 스스로 제어하는 기술을 개발함", false, 0),
    ];
    assert_eq!(looks, expected.map(|(t, b, c)| (t.to_string(), b, c)));
    // Its line breaks are out of date; the next paragraph's are not.
    assert!(p.line_segments.is_empty());

    // The same edits without the colour.
    let file = s.save(false).unwrap();
    assert!(file.check.ok, "{:?}", file.check);
    assert_eq!(file.check.replaced, 2);
    let doc = HwpxReader.read(&file.bytes).unwrap();
    let p = doc.sections[0].paragraphs.iter().find(|p| p.text == now).unwrap();
    let looks: Vec<(u32, bool, u32)> = p
        .char_shape_runs
        .iter()
        .map(|r| (r.start, &doc.doc_info.char_shapes[r.char_shape_id as usize]))
        .map(|(at, shape)| (at, shape.bold(), shape.color))
        .collect();
    assert_eq!(looks, [(0, false, 0), (12, true, 0), (21, false, 0)]);
}

#[test]
fn new_paragraphs_look_like_the_one_before() {
    let mut s = open(None);
    let r = s.apply_json(r##"[{"op":"insert","after":"s0-p5","text":"- 첫째\n# 둘째"},{"op":"insert","before":"s0-p12-c0-r2c1","text":"칸 안"},{"op":"insert","after":"s0-p12-c0","text":"표 뒤","like":"s0-p5"}]"##).unwrap();
    assert_eq!(r.applied.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["new-1", "new-2", "new-3", "new-4"]);
    let text = read(&s);
    assert!(text.contains("취약함\n[new-1] - 첫째\n[new-2] # 둘째\n[s0-p6]"), "{text}");
    assert!(text.contains("r2c1 [new-3] 칸 안 | r2c1-p0: 온도 예측"), "{text}");
    assert!(text.contains("r4c4: 72시간\n[new-4] 표 뒤\n"), "{text}");
    let (doc, p) = saved(&s, "# 둘째");
    let like = doc.sections[0].paragraphs.iter().find(|p| p.text.starts_with("- 통신이")).unwrap();
    assert_eq!(p.header.para_shape_id, like.header.para_shape_id);
    assert_eq!(p.char_shape_runs, like.char_shape_runs);
    // And can be edited and taken out like any other.
    let r = s.apply_json(r##"[{"op":"replace","id":"new-1","old":"첫째","new":"하나"},{"op":"delete","id":"new-2","old":"# 둘째"}]"##).unwrap();
    assert_eq!(r.applied.len(), 2);
    let kinds: Vec<_> = s.changes().iter().map(|c| (c.kind, c.after.clone())).collect();
    assert_eq!(kinds, ["- 하나", "칸 안", "표 뒤"].map(|t| ("insert", t.to_string())));
}

#[test]
fn what_does_not_fit_is_left_out_and_said() {
    let mut s = open(None);
    let before = s.markdown();
    let r = s
        .apply_json(
            r#"[{"op":"replace","id":"s0-p99","old":"가","new":"나"},
                {"op":"replace","id":"s0-p5","old":"없는 말","new":"나"},
                {"op":"replace","id":"s0-p16-c0-r1c2","old":"0","new":"1"},
                {"op":"replace","id":"s0-p5","old":"","new":"나"},
                {"op":"replace","id":"s0-p8","old":"함: ⟦수식⟧","new":"함"},
                {"op":"replace","id":"s0-p5","old":"통신","new":"통신\n새 문단"},
                {"op":"replace","id":"s0-p5","old":"통신","new":"\u0007"},
                {"op":"replace","id":"s0-p12","old":"","new":"표 앞"},
                {"op":"replace","id":"s0-p0-c0-r0c0","old":"스마트","new":"똑똑한"},
                {"op":"delete","id":"s0-p8","old":"온실"},
                {"op":"delete","id":"s0-p16-c0-r1c2","old":"96,000"},
                {"op":"delete","id":"s0-p5","old":"다른 글"},
                {"op":"insert","text":"어디에"},
                {"op":"rewrite","id":"s0-p5"}]"#,
        )
        .unwrap();
    assert_eq!(r.applied, []);
    assert_eq!(r.skipped.len(), 14, "{r:#?}");
    assert_eq!(r.skipped[1].current.as_deref(), Some("- 통신이 끊기면 제어가 멈춰 한파·폭염에 취약함"));
    assert!(r.skipped[2].reason.contains("3번"), "{}", r.skipped[2].reason);
    assert!(r.skipped[8].reason.contains("문단이 2개"), "{}", r.skipped[8].reason);
    assert_eq!(s.markdown(), before);
    assert!(s.apply_json("{}").is_err());
}

#[test]
fn alike_characters_are_found_and_kept() {
    let mut s = open(None);
    // The document has `·`; a model may well write `ㆍ`.
    let r = s.apply_json(r#"[{"op":"replace","id":"s0-p5","old":"한파ㆍ폭염에 취약함","new":"한파ㆍ폭염에 매우 취약함"}]"#).unwrap();
    assert_eq!(r.applied[0].text, "- 통신이 끊기면 제어가 멈춰 한파·폭염에 매우 취약함");
    // Undone, it is as if it had never been.
    s.apply_json(r#"[{"op":"replace","id":"s0-p5","old":"매우 ","new":""}]"#).unwrap();
    assert_eq!(s.changes(), []);
    assert_eq!(s.markdown(), open(None).markdown());
}

#[test]
fn equations_and_blank_cells_can_be_filled_in() {
    let mut s = open(None);
    let r = s.apply_json(r#"[{"op":"replace","id":"eqn-s0-p8-c0","old":"tau A I","new":"{tau A I} over 2"},{"op":"replace","id":"s0-p14-c0-r2c1","old":"","new":"●"}]"#).unwrap();
    assert_eq!(r.applied.len(), 2, "{r:?}");
    assert!(s.save(true).unwrap().check.ok);
    assert!(s.markdown().contains("SCRIPT: C {dT} over {dt} = Q _{h} + {tau A I} over 2 - U A"));
    assert!(read(&s).contains("r2c1: ● |"));
}

#[test]
fn rows_after_a_nested_table_say_whose_they_are() {
    let mut doc = HwpxReader.read(PLAN).unwrap();
    let nested = doc.sections[0].paragraphs[1].clone();
    let table = doc.sections[0].paragraphs[12].controls.iter_mut().find_map(|c| match &mut c.kind {
        ControlKind::Table(t) => Some(t),
        _ => None,
    });
    let cell = table.unwrap().cells.iter_mut().find(|c| (c.row, c.col) == (2, 1)).unwrap();
    cell.paragraphs.push(nested);
    let s = Session::open(&doc, None).unwrap();
    let text = read(&s);
    let (_, after) = text.split_once("(표 s0-p12-c0의 r2c1 끝)\n").unwrap_or_else(|| panic!("{text}"));
    assert!(after.starts_with("r2c2: ±2.5 ℃"), "{after}");
}

/// The cells of the table at paragraph `at`: row, col, spans, first text.
fn cells(doc: &IrDocument, at: usize) -> Vec<(u16, u16, u16, u16, String)> {
    let t = doc.sections[0].paragraphs[at].controls.iter().find_map(|c| match &c.kind {
        ControlKind::Table(t) => Some(t),
        _ => None,
    });
    let cell = |c: &hwp_transpiler_core::ir::TableCell| (c.row, c.col, c.row_span, c.col_span, c.paragraphs[0].text.clone());
    t.unwrap().cells.iter().map(cell).collect()
}

#[test]
fn table_rows_come_and_go() {
    let mut s = open(Some("#FF0000"));
    // `직접비` is merged over rows 1 to 3; ids stay what they were.
    let r = s
        .apply_json(
            r#"[{"op":"insert_row","after":"s0-p16-c0-r3","cells":["위탁연구비","10,000","12,000","22,000"]},
                {"op":"delete_row","id":"s0-p16-c0-r1","old":"인건비"},
                {"op":"insert_row","before":"s0-p16-c0-r2c1"},
                {"op":"replace","id":"s0-p16-c0-n2c1","old":"","new":"학생인건비"},
                {"op":"replace","id":"s0-p16-c0-r4c2","old":"36,000","new":"37,000"}]"#,
        )
        .unwrap();
    assert_eq!(r.skipped, []);
    assert_eq!(r.applied[0].id, "s0-p16-c0-n1");
    let text = read(&s);
    assert!(text.contains("[표 s0-p16-c0] 7행 5열\n"), "{text}");
    assert!(text.contains("\nr1c0(4×1): 직접비 | n2c1: 학생인건비 | n2c2:  | n2c3:  | n2c4: \nr2c1: 연구"), "{text}");
    assert!(text.contains("\nn1c1: 위탁연구비 | n1c2: 10,000 | n1c3: 12,000 | n1c4: 22,000\nr4c0(1×2): 간접비 | r4c2: 37,000"), "{text}");
    let changes: Vec<_> = s.changes().into_iter().map(|c| (c.kind, c.id, c.before + &c.after)).collect();
    let expected = [
        ("insert_row", "s0-p16-c0-n2", "학생인건비 |  |  | "),
        ("insert_row", "s0-p16-c0-n1", "위탁연구비 | 10,000 | 12,000 | 22,000"),
        ("replace", "s0-p16-c0-r4c2-p0", "36,00037,000"),
        ("delete_row", "s0-p16-c0-r1", "인건비 | 96,000 | 108,000 | 204,000"),
    ];
    assert_eq!(changes, expected.map(|(k, i, t)| (k, i.to_string(), t.to_string())));

    let file = s.save(true).unwrap();
    assert!(file.check.ok, "{:?}", file.check);
    assert_eq!((file.check.rows_inserted, file.check.rows_deleted, file.check.inserted), (2, 1, 0));
    let doc = HwpxReader.read(&file.bytes).unwrap();
    let all = cells(&doc, 16);
    let first: Vec<_> = all.iter().filter(|c| c.1 < 2).map(|c| (c.0, c.1, c.2, c.3, c.4.as_str())).collect();
    let expected = [
        (0, 0, 1, 2, "구분"),
        (1, 0, 4, 1, "직접비"),
        (1, 1, 1, 1, "학생인건비"),
        (2, 1, 1, 1, "연구시설·장비비"),
        (3, 1, 1, 1, "연구활동비"),
        (4, 1, 1, 1, "위탁연구비"),
        (5, 0, 1, 2, "간접비"),
        (6, 0, 1, 2, "합 계"),
    ];
    assert_eq!(first, expected);
    assert_eq!(all.iter().map(|c| c.2 * c.3).sum::<u16>(), 7 * 5);

    // Put in and taken out again, there is nothing left of it.
    let mut s = open(None);
    s.apply_json(r#"[{"op":"insert_row","before":"s0-p1-c0-r1","cells":["가","나","다"]},{"op":"delete_row","id":"s0-p1-c0-n1","old":"나"}]"#).unwrap();
    assert_eq!(s.changes(), []);
    assert_eq!(s.markdown(), open(None).markdown());
}

#[test]
fn rows_that_only_moved_keep_their_lines() {
    let original = HwpxReader.read(PLAN).unwrap();
    let mut s = Session::open(&original, None).unwrap();
    s.apply_json(r#"[{"op":"insert_row","after":"s0-p12-c0-r2","cells":["2","가","나","다","라"]}]"#).unwrap();
    let doc = hwp_transpiler_codec::import::markdown_llm::from_llm_markdown(&format!("{}\n\n{}", s.markdown(), s.assets())).unwrap();
    let ControlKind::Table(t) = &doc.sections[0].paragraphs[12].controls[0].kind else { panic!() };
    for c in &t.cells {
        assert_eq!(c.paragraphs[0].line_segments.is_empty(), c.row == 3, "{} {}", c.row, c.paragraphs[0].text);
    }
}

#[test]
fn row_edits_that_do_not_fit_are_left_out() {
    let mut s = open(None);
    let before = s.markdown();
    let r = s
        .apply_json(
            r#"[{"op":"insert_row","after":"s0-p12-c0-r4","cells":["4"]},
                {"op":"insert_row","after":"s0-p12-c0-r0c0"},
                {"op":"insert_row","after":"s0-p12-c0"},
                {"op":"insert_row","after":"s0-p12-c0-r9"},
                {"op":"insert_row","after":"s0-p5"},
                {"op":"insert_row","cells":["가"]},
                {"op":"delete_row","id":"s0-p0-c0-r0","old":"스마트"},
                {"op":"delete_row","id":"s0-p16-c0-r2","old":"없는 글"},
                {"op":"delete_row","id":"s0-p16-c0-r2","old":""}]"#,
        )
        .unwrap();
    assert_eq!(r.applied, []);
    assert_eq!(r.skipped.len(), 9);
    assert!(r.skipped[0].reason.contains("5개입니다") && r.skipped[0].reason.contains("r4c0: 3 | r4c1: 통신"), "{r:#?}");
    assert!(r.skipped[7].reason.ends_with("연구시설·장비비 | 62,000 | 38,000 | 100,000"), "{r:#?}");
    assert_eq!(s.markdown(), before);
    // A chart drawn with the backgrounds of blank cells.
    let r = s.apply_json(r#"[{"op":"insert_row","after":"s0-p14-c0-r5"}]"#).unwrap();
    assert!(r.applied[0].note.as_ref().is_some_and(|n| n.contains("배경")), "{r:?}");
}

/// The colour and boldness of each piece of a paragraph.
fn colors(doc: &IrDocument, p: &Paragraph) -> Vec<(String, u32, bool)> {
    let units: Vec<u16> = p.text.encode_utf16().collect();
    let runs = &p.char_shape_runs;
    (0..runs.len())
        .map(|i| {
            let end = runs.get(i + 1).map_or(units.len(), |n| n.start as usize);
            let shape = &doc.doc_info.char_shapes[runs[i].char_shape_id as usize];
            (String::from_utf16_lossy(&units[runs[i].start as usize..end]), shape.color, shape.bold())
        })
        .collect()
}

#[test]
fn text_takes_a_colour_and_stays_as_it_was() {
    let mut s = open(Some("#FF0000"));
    let before = read(&s);
    let r = s
        .apply_json(
            r##"[{"op":"color","id":"s0-p7","old":"내부 온도를 30분","color":"#0000ff"},
                 {"op":"color","id":"s0-p16-c0-r1","color":"#00AA00"}]"##,
        )
        .unwrap();
    assert_eq!((r.applied.len(), r.skipped.len()), (2, 0), "{r:?}");
    assert_eq!(r.applied[0].text, "색 #0000FF: 내부 온도를 30분");
    assert_eq!(read(&s), before);
    let changes = s.changes();
    assert!(changes.iter().all(|c| c.kind == "color"), "{changes:?}");
    assert_eq!((changes[0].before.as_str(), changes[0].after.as_str()), ("내부 온도를 30분", "#0000FF"));

    // Asked for, so it doesn't depend on the marks.
    for marked in [true, false] {
        let file = s.save(marked).unwrap();
        assert!(file.check.ok, "{:?}", file.check);
        assert_eq!((file.check.colored, file.check.replaced), (6, 0));
        let doc = HwpxReader.read(&file.bytes).unwrap();
        let p = &doc.sections[0].paragraphs[7];
        let looks = colors(&doc, p);
        let looks: Vec<_> = looks.iter().map(|l| (l.0.as_str(), l.1, l.2)).collect();
        let expected = [
            ("○ 온실 ", 0, false),
            ("내부 온도를 ", 0xFF0000, false),
            ("30분", 0xFF0000, true),
            (" 앞서 예측", 0, true),
            ("하고, 통신이 끊겨도 스스로 제어하는 기술을 개발함", 0, false),
        ];
        assert_eq!(looks, expected);
        let table = doc.sections[0].paragraphs[16].controls.iter().find_map(|c| match &c.kind {
            ControlKind::Table(t) => Some(t),
            _ => None,
        });
        for c in &table.unwrap().cells {
            let green = colors(&doc, &c.paragraphs[0]).iter().all(|l| l.1 == 0x00AA00);
            // The merged cell starts in that row, too.
            assert_eq!(green, c.row == 1, "{}", c.paragraphs[0].text);
        }
    }

    // Lines break where they did: a colour has no width.
    let lines = |bytes: &[u8]| {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let xml = std::io::read_to_string(zip.by_name("Contents/section0.xml").unwrap()).unwrap();
        xml.matches("<hp:lineseg ").count()
    };
    assert_eq!(lines(&s.save(false).unwrap().bytes), lines(&open(None).save(false).unwrap().bytes));
}

#[test]
fn colours_and_edits_go_together() {
    let mut s = open(Some("#FF0000"));
    let r = s
        .apply_json(
            r##"[{"op":"color","id":"s0-p7","old":"30분 앞서","color":"#0000FF"},
                 {"op":"replace","id":"s0-p7","old":"30분","new":"60분"},
                 {"op":"replace","id":"s0-p7","old":"개발함","new":"만듦"},
                 {"op":"insert","after":"s0-p7","text":"○ 새 글"},
                 {"op":"color","id":"new-1","color":"#0000FF"},
                 {"op":"insert_row","after":"s0-p16-c0-r3","cells":["위탁연구비","1","2","3"]},
                 {"op":"color","id":"s0-p16-c0-n1","color":"#0000FF"}]"##,
        )
        .unwrap();
    assert_eq!(r.skipped, []);
    let (doc, p) = saved(&s, "○ 온실 내부 온도를 60분 앞서 예측하고, 통신이 끊겨도 스스로 제어하는 기술을 만듦");
    let blue: String = colors(&doc, &p).into_iter().filter(|l| l.1 == 0xFF0000).map(|l| l.0).collect();
    let red: String = colors(&doc, &p).into_iter().filter(|l| l.1 == 0xFF).map(|l| l.0).collect();
    assert_eq!((blue.as_str(), red.as_str()), ("60분 앞서", "만듦"));
    let (doc, p) = saved(&s, "○ 새 글");
    assert_eq!(colors(&doc, &p), [("○ 새 글".to_string(), 0xFF0000, false)]);

    // The words back as they were, the colour stays, and so does bold.
    s.apply_json(
        r#"[{"op":"replace","id":"s0-p7","old":"60분","new":"30분"},{"op":"replace","id":"s0-p7","old":"만듦","new":"개발함"}]"#,
    )
    .unwrap();
    assert_eq!(s.changes().iter().filter(|c| c.id == "s0-p7").map(|c| c.kind).collect::<Vec<_>>(), ["color"]);
    let (doc, p) = saved(&s, "○ 온실 내부 온도를 30분 앞서 예측하고, 통신이 끊겨도 스스로 제어하는 기술을 개발함");
    let bold: String = colors(&doc, &p).into_iter().filter(|l| l.2).map(|l| l.0).collect();
    assert_eq!(bold, "30분 앞서 예측");

    // And through the Markdown.
    let again = Session::from_markdown(&s.markdown(), s.assets()).unwrap();
    assert_eq!(again.markdown(), s.markdown());
}

#[test]
fn colours_that_do_not_fit_are_left_out() {
    let mut s = open(Some("#FF0000"));
    let whole = s.markdown();
    let r = s
        .apply_json(
            r##"[{"op":"color","id":"s0-p7","color":"red"},
                 {"op":"color","id":"s0-p7","old":"없는 글","color":"#0000FF"},
                 {"op":"color","id":"s0-p16-c0","old":"100,000","color":"#0000FF"},
                 {"op":"color","id":"s0-p7","old":"","color":"#0000FF"},
                 {"op":"color","id":"s0-p99","color":"#0000FF"},
                 {"op":"color","id":"s0-p16-c0-r99","color":"#0000FF"},
                 {"op":"color","id":"eqn-s0-p8-c0","color":"#0000FF"}]"##,
        )
        .unwrap();
    let why: Vec<&str> = r.skipped.iter().map(|x| x.reason.as_str()).collect();
    let expected = ["#FF0000처럼", "없습니다", "2번 나옵니다", "비었습니다", "없거나", "없거나", "수식"];
    assert_eq!(why.len(), expected.len(), "{why:?}");
    assert!(why.iter().zip(expected).all(|(w, e)| w.contains(e)), "{why:?}");
    assert_eq!(s.markdown(), whole);
    let r = open(None).apply_json(r##"[{"op":"color","id":"s0-p7","color":"#0000FF"}]"##).unwrap();
    assert_eq!(r.skipped.len(), 1);
    // A whole table.
    let r = s.apply_json(r##"[{"op":"color","id":"s0-p16-c0","color":"#0000FF"}]"##).unwrap();
    assert_eq!(r.skipped, []);
    assert!(s.save(true).unwrap().check.ok);
}

/// The first section of a file.
fn section(bytes: &[u8]) -> String {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = String::new();
    zip.by_name("Contents/section0.xml").unwrap().read_to_string(&mut out).unwrap();
    out
}

#[test]
fn what_was_not_edited_keeps_its_xml() {
    const MATH: &[u8] = include_bytes!("fixtures/hwp-samples/math.hwpx");
    for file in [PLAN, MATH] {
        let s = Session::open(&HwpxReader.read(file).unwrap(), Some("#FF0000")).unwrap();
        assert!(section(&s.save(true).unwrap().bytes) == section(file));
    }

    // One cell: all before its paragraph and all after it, but for the
    // line that holds the table.
    let mut s = open(None);
    let edits = r#"[{"op": "replace", "id": "s0-p12-c0-r2c1", "old": "30분", "new": "60분"}]"#;
    assert_eq!(s.apply(&serde_json::from_str::<Vec<Edit>>(edits).unwrap()).skipped, []);
    let file = s.save(false).unwrap();
    assert!(file.check.ok, "{:?}", file.check);
    let (old, new) = (section(PLAN), section(&file.bytes));
    let paragraphs = |xml: &str| xml.split("<hp:p ").map(str::to_string).collect::<Vec<_>>();
    let (a, b) = (paragraphs(&old), paragraphs(&new));
    assert_eq!(a.len(), b.len());
    let other: Vec<&String> = a.iter().zip(&b).filter(|(x, y)| x != y).map(|x| x.1).collect();
    assert_eq!(other.len(), 2, "{other:#?}");
    assert!(other[0].contains("60분"));
}

#[test]
fn a_comment_the_export_does_not_carry_stays() {
    let mut doc = HwpxReader.read(PLAN).unwrap();
    let xml = String::from_utf8(doc.sections[0].stream_bytes.clone().unwrap()).unwrap();
    let with = xml.replacen("</hp:equation>", "<hp:shapeComment>수식입니다.</hp:shapeComment></hp:equation>", 1);
    assert_ne!(xml, with);
    doc.sections[0].stream_bytes = Some(with.into_bytes());
    let mut s = Session::open(&doc, None).unwrap();
    // The paragraph with the equation, a row, and the equation itself.
    let edits = r#"[
        {"op": "insert_row", "after": "s0-p16-c0-r3", "cells": ["위탁연구비", "1", "2", "3"]},
        {"op": "replace", "id": "s0-p8", "old": "모델링함", "new": "모델로 만듦"},
        {"op": "replace", "id": "eqn-s0-p8-c0", "old": "C", "new": "K"}
    ]"#;
    assert_eq!(s.apply(&serde_json::from_str::<Vec<Edit>>(edits).unwrap()).skipped, []);
    let file = s.save(true).unwrap();
    assert!(file.check.ok, "{:?}", file.check);
    let new = section(&file.bytes);
    assert!(new.contains("<hp:shapeComment>수식입니다.</hp:shapeComment></hp:equation>"));
    assert!(new.contains("위탁연구비") && new.contains("모델로 만듦"));
}

#[test]
fn a_note_next_to_edited_text_keeps_its_look() {
    let mut doc = HwpxReader.read(PLAN).unwrap();
    let xml = String::from_utf8(doc.sections[0].stream_bytes.clone().unwrap()).unwrap();
    // One mark in the look of a cell's text, one in its own, and after
    // them the end of the paragraph in a third.
    let mark = |kind: &str| format!(r#"<hp:ctrl><hp:newNum num="1" numType="{kind}"/></hp:ctrl>"#);
    let notes = format!(
        r#"{}</hp:run><hp:run charPrIDRef="1">{}</hp:run>"#,
        mark("FOOTNOTE"),
        mark("ENDNOTE")
    );
    let at = xml.find("(30분)").unwrap();
    let end = at + xml[at..].find("</hp:run>").unwrap();
    let run = xml[..at].rfind("<hp:run ").unwrap();
    let tag = &xml[run..run + xml[run..].find('>').unwrap() + 1];
    let rest = &xml[end + "</hp:run>".len()..];
    let with = format!(r#"{}{notes}<hp:run charPrIDRef="2"/>{rest}"#, &xml[..end]);
    doc.sections[0].stream_bytes = Some(with.into_bytes());
    let doc = HwpxReader.read(&HwpxWriter::default().write(&doc).unwrap()).unwrap();
    let mut s = Session::open(&doc, Some("#FF0000")).unwrap();
    let edits = r##"[{"op": "color", "id": "s0-p12-c0-r2c1", "color": "#0000FF"}]"##;
    assert_eq!(s.apply(&serde_json::from_str::<Vec<Edit>>(edits).unwrap()).skipped, []);
    for marked in [true, false] {
        let file = s.save(marked).unwrap();
        assert!(file.check.ok, "{:?}", file.check);
        let new = section(&file.bytes);
        assert!(new.contains(&format!("{tag}{notes}")));
        // And the rest is still the source's.
        assert!(new.contains("<hp:shapeComment>"));
    }
    // A mark in the look of the text it follows, where that is marked.
    let xml = section(PLAN);
    let at = xml.find("(30분)").unwrap();
    let end = at + xml[at..].find("</hp:run>").unwrap();
    let with = format!("{}{}{}", &xml[..end], mark("FOOTNOTE"), &xml[end..]);
    let mut doc = HwpxReader.read(PLAN).unwrap();
    doc.sections[0].stream_bytes = Some(with.into_bytes());
    let doc = HwpxReader.read(&HwpxWriter::default().write(&doc).unwrap()).unwrap();
    let mut s = Session::open(&doc, Some("#FF0000")).unwrap();
    let edits = r#"[{"op": "replace", "id": "s0-p12-c0-r2c1", "old": "(30분)", "new": "한 시간 뒤"}]"#;
    assert_eq!(s.apply(&serde_json::from_str::<Vec<Edit>>(edits).unwrap()).skipped, []);
    let file = s.save(true).unwrap();
    assert!(file.check.ok, "{:?}", file.check);
    let new = section(&file.bytes);
    assert!(new.contains(&format!("{tag}{}", mark("FOOTNOTE"))));
    assert!(new.contains("<hp:shapeComment>"));
}
