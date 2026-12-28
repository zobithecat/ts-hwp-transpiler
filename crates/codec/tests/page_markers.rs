//! Page numbers recovered from the saved layout cache, checked against
//! real documents. Expected pages were cross-checked with rhwp's own
//! paginator (`getPositionOfPage`), which agrees paragraph-for-paragraph
//! on these files. Fixtures live in the git-ignored `test/` dir; tests
//! skip when absent.

use hwp_transpiler_codec::export::{markdown, pages};
use hwp_transpiler_codec::hwp::HwpReader;
use hwp_transpiler_codec::hwpx::HwpxReader;
use hwp_transpiler_core::ir::{IrDocument, Reader};
use std::path::Path;

fn load(rel: &str) -> Option<IrDocument> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel);
    let bytes = std::fs::read(&path).ok().or_else(|| {
        eprintln!("skipping: {rel} not present");
        None
    })?;
    Some(if rel.ends_with(".hwpx") { HwpxReader.read(&bytes) } else { HwpReader.read(&bytes) }.expect("read"))
}

fn firsts(map: &pages::PageMap) -> Vec<u32> {
    map.sections[0].iter().map(|p| p.first).collect()
}

/// HWP5 plan with 1×1 wrapper tables that run over up to five pages —
/// counted from the page restarts inside the cells' own line cache.
#[test]
fn trl_plan_hwp_pages() {
    let Some(doc) = load("test/260420-1. 연구개발계획서(서식)[TRL점프업 1단계]_대진대_수정_1430_fin.hwp") else {
        return;
    };
    let map = pages::page_map(&doc).expect("layout cache");
    assert_eq!(map.total, 24);
    let p = &map.sections[0];
    assert_eq!((p[11].first, p[11].last), (4, 8), "wrapper table spans pages 4–8");
    assert_eq!(p[19].first, 9);
    assert_eq!(p[48].first, 20, "line restarting at 0 after a split table opens a page");
    assert_eq!(p[57].first, 24);
}

/// HWPX: line layout read from the verbatim section XML.
#[test]
fn application_guide_hwpx_pages() {
    let Some(doc) = load("test/[붙임1] 신청방법 신청 및 지원 제외사항 등 기타 유의사항.hwpx") else {
        return;
    };
    let map = pages::page_map(&doc).expect("layout cache");
    assert_eq!(map.total, 9);
    let f = firsts(&map);
    assert!(f.windows(2).all(|w| w[0] <= w[1]), "pages never go backwards");
    assert_eq!(f[0], 1);
}

#[test]
fn markers_land_in_both_markdown_paths() {
    let Some(doc) = load("test/260420-1. 연구개발계획서(서식)[TRL점프업 1단계]_대진대_수정_1430_fin.hwp") else {
        return;
    };
    let on = markdown::MdOptions { page_markers: true, ..Default::default() };
    let human = markdown::to_markdown_with(&doc, &on);
    assert!(human.contains("<!-- 쪽 1/24 -->"));
    assert!(human.contains("<!-- 쪽 4–8/24 -->"));
    assert!(human.contains("<!-- 쪽 24/24 -->"));
    // Each page announced once, in order (spans aside).
    let singles: Vec<u32> = human
        .lines()
        .filter_map(|l| l.strip_prefix("<!-- 쪽 ")?.strip_suffix("/24 -->")?.parse().ok())
        .collect();
    assert!(singles.windows(2).all(|w| w[0] < w[1]), "{singles:?}");

    let llm = markdown::to_markdown_with(
        &doc,
        &markdown::MdOptions { llm: Some(Default::default()), ..on },
    );
    assert!(llm.contains("<!-- 쪽 24/24 -->"));

    let off = markdown::to_markdown_with(&doc, &markdown::MdOptions::default());
    assert!(!off.contains("<!-- 쪽"));
}
