//! Editing by paragraph id, on the README's example document.

use hwp_transpiler_codec::edit::{ReadOptions, Session};
use hwp_transpiler_codec::hwpx::HwpxReader;
use hwp_transpiler_core::ir::{ControlKind, IrDocument, Paragraph, Reader};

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
