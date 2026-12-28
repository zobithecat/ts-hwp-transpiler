//! Empty frames for pictures whose image isn't there.
//!
//! A Markdown export without images keeps where every picture stood and
//! how large it was. Hangul 2014 doesn't take a reference to an image
//! the package lacks, so such a picture becomes a rectangle with the
//! same geometry, placement and caption, and nothing in it.

use std::borrow::Cow;

use super::writer::attr_value;

/// Thin grey outline: visible on screen, light on paper.
const OUTLINE: &str = concat!(
    r##"<hp:lineShape color="#A6A6A6" width="33" style="SOLID" endCap="FLAT" headStyle="NORMAL" "##,
    r#"tailStyle="NORMAL" headfill="1" tailfill="1" headSz="MEDIUM_MEDIUM" tailSz="MEDIUM_MEDIUM" "#,
    r#"outlineStyle="NORMAL" alpha="0"/>"#,
);

/// Replace what refers to an image that isn't `known`: pictures and
/// OLE objects by empty frames, image fills and image bullets by none.
pub(crate) fn blank_missing_images<'a>(
    xml: &'a str,
    known: &dyn Fn(&str) -> bool,
) -> Cow<'a, str> {
    if !references(xml).any(|id| !known(id)) {
        return Cow::Borrowed(xml);
    }
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some((at, name)) = next_element(rest, &["hp:pic", "hp:ole", "hc:fillBrush", "hh:bullet"]) {
        let Some(end) = element_end(&rest[at..], name).map(|n| at + n) else { break };
        out.push_str(&rest[..at]);
        let element = &rest[at..end];
        match name {
            "hp:pic" | "hp:ole" => out.push_str(&object(element, name, known)),
            _ if references(element).all(known) => out.push_str(element),
            "hh:bullet" => out.push_str(&plain_bullet(element)),
            // An image fill; the brush holds nothing else.
            _ => {}
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn references(xml: &str) -> impl Iterator<Item = &str> {
    xml.split(r#"binaryItemIDRef=""#)
        .skip(1)
        .filter_map(|s| s.split('"').next())
        // Fonts that aren't embedded carry an empty one.
        .filter(|id| !id.is_empty())
}

/// The first of these elements to open in `xml`.
fn next_element<'n>(xml: &str, names: &[&'n str]) -> Option<(usize, &'n str)> {
    let mut from = 0;
    while let Some(at) = xml[from..].find('<').map(|i| from + i) {
        let tag = &xml[at + 1..];
        let found = names.iter().find(|n| {
            tag.strip_prefix(**n).is_some_and(|r| r.starts_with([' ', '>', '/']))
        });
        if let Some(name) = found {
            return Some((at, name));
        }
        from = at + 1;
    }
    None
}

/// Length of the element `xml` starts with.
fn element_end(xml: &str, name: &str) -> Option<usize> {
    let close = format!("</{name}>");
    let head = xml.find('>')? + 1;
    if xml[..head].ends_with("/>") {
        return Some(head);
    }
    let mut at = head;
    loop {
        let end = at + xml[at..].find(&close)?;
        match next_element(&xml[at..end], &[name]) {
            // One of its own kind inside, in a caption.
            Some((inner, _)) => at += inner + element_end(&xml[at + inner..], name)?,
            None => return Some(end + close.len()),
        }
    }
}

/// The elements directly inside `element`, with their names.
fn children(element: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let Some(mut at) = element.find('>').map(|i| i + 1) else { return out };
    while let Some(i) = element[at..].find('<') {
        let from = at + i;
        let tag = &element[from + 1..];
        let name = &tag[..tag.find([' ', '>', '/']).unwrap_or(0)];
        if name.is_empty() {
            break;
        }
        let Some(len) = element_end(&element[from..], name) else { break };
        out.push((name, &element[from..from + len]));
        at = from + len;
    }
    out
}

fn object(element: &str, name: &str, known: &dyn Fn(&str) -> bool) -> String {
    let parts = children(element);
    let part = |name: &str| parts.iter().find(|(n, _)| *n == name).map_or("", |(_, xml)| *xml);
    let head = &element[..element.find('>').map_or(0, |i| i + 1)];
    let own = if name == "hp:pic" { part("hc:img") } else { head };
    let caption = blank_missing_images(part("hp:caption"), known);
    if references(own).all(known) {
        return element.replacen(part("hp:caption"), &caption, usize::from(!caption.is_empty()));
    }

    let mut out = String::from("<hp:rect");
    for attr in [
        "id", "zOrder", "numberingType", "textWrap", "textFlow", "lock", "dropcapstyle", "href",
        "groupLevel", "instid",
    ] {
        if let Some(value) = attr_value(head, attr) {
            out.push_str(&format!(r#" {attr}="{value}""#));
        }
    }
    out.push_str(r#" ratio="0">"#);
    for name in ["hp:offset", "hp:orgSz", "hp:curSz", "hp:flip", "hp:rotationInfo", "hp:renderingInfo"] {
        out.push_str(part(name));
    }
    out.push_str(OUTLINE);
    let corners = children(part("hp:imgRect"));
    if corners.len() == 4 {
        out.extend(corners.iter().map(|(_, xml)| *xml));
    } else {
        let size = |name| attr_value(part("hp:orgSz"), name).unwrap_or("0");
        let (w, h) = (size("width"), size("height"));
        for (i, (x, y)) in [("0", "0"), (w, "0"), (w, h), ("0", h)].iter().enumerate() {
            out.push_str(&format!(r#"<hc:pt{i} x="{x}" y="{y}"/>"#));
        }
    }
    for name in ["hp:sz", "hp:pos", "hp:outMargin"] {
        out.push_str(part(name));
    }
    out.push_str(&caption);
    out.push_str(part("hp:shapeComment"));
    out.push_str("</hp:rect>");
    out
}

/// The bullet's character instead of its image.
fn plain_bullet(element: &str) -> String {
    let mut out = element.replacen(r#"useImage="1""#, r#"useImage="0""#, 1);
    if let Some((at, name)) = next_element(&out, &["hc:img"]) {
        if let Some(len) = element_end(&out[at..], name) {
            out.replace_range(at..at + len, "");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(image: &str, caption: &str) -> String {
        format!(
            concat!(
                r#"<hp:pic id="7" zOrder="3" textWrap="SQUARE" groupLevel="0" instid="9" reverse="0">"#,
                r#"<hp:offset x="0" y="0"/><hp:orgSz width="400" height="300"/><hp:curSz width="200" height="150"/>"#,
                r#"<hp:rotationInfo angle="90"/><hp:renderingInfo><hc:scaMatrix e1="0.5"/></hp:renderingInfo>"#,
                r#"<hp:imgRect><hc:pt0 x="0" y="0"/><hc:pt1 x="400" y="0"/><hc:pt2 x="400" y="300"/>"#,
                r#"<hc:pt3 x="0" y="300"/></hp:imgRect><hp:imgClip left="0"/>"#,
                r#"<hc:img binaryItemIDRef="{}" bright="0"/><hp:effects/><hp:sz width="150" height="200"/>"#,
                r#"<hp:pos treatAsChar="1"/><hp:outMargin left="5"/>{}<hp:shapeComment>설명</hp:shapeComment></hp:pic>"#,
            ),
            image, caption,
        )
    }

    fn known(id: &str) -> bool {
        id == "image1"
    }

    #[test]
    fn a_missing_picture_leaves_its_frame() {
        let xml = format!("<hp:run>{}{}</hp:run>", pic("image1", ""), pic("image2", ""));
        let out = blank_missing_images(&xml, &known);
        let expected = format!(
            concat!(
                "<hp:run>{}",
                r#"<hp:rect id="7" zOrder="3" textWrap="SQUARE" groupLevel="0" instid="9" ratio="0">"#,
                r#"<hp:offset x="0" y="0"/><hp:orgSz width="400" height="300"/><hp:curSz width="200" height="150"/>"#,
                r#"<hp:rotationInfo angle="90"/><hp:renderingInfo><hc:scaMatrix e1="0.5"/></hp:renderingInfo>{}"#,
                r#"<hc:pt0 x="0" y="0"/><hc:pt1 x="400" y="0"/><hc:pt2 x="400" y="300"/><hc:pt3 x="0" y="300"/>"#,
                r#"<hp:sz width="150" height="200"/><hp:pos treatAsChar="1"/><hp:outMargin left="5"/>"#,
                "<hp:shapeComment>설명</hp:shapeComment></hp:rect></hp:run>",
            ),
            pic("image1", ""),
            OUTLINE,
        );
        assert_eq!(out, expected);
    }

    #[test]
    fn nothing_missing_changes_nothing() {
        let xml = pic("image1", "<hp:caption><hp:t>제목</hp:t></hp:caption>");
        assert!(matches!(blank_missing_images(&xml, &known), Cow::Borrowed(_)));
    }

    #[test]
    fn captions_stay_and_may_hold_pictures() {
        for outer in ["image1", "image2"] {
            let caption = |inner: &str| format!("<hp:caption><hp:t>제목</hp:t>{inner}</hp:caption>");
            let inner = pic("image3", "");
            let out = blank_missing_images(&pic(outer, &caption(&inner)), &known).into_owned();
            let blank = blank_missing_images(&inner, &known).into_owned();
            assert!(blank.starts_with("<hp:rect "));
            assert!(out.contains(&caption(&blank)), "{out}");
            assert_eq!(out.starts_with("<hp:pic "), outer == "image1");
        }
    }

    #[test]
    fn grouped_pictures_and_ole_objects() {
        let ole = concat!(
            r#"<hp:ole id="1" groupLevel="1" binaryItemIDRef="ole2"><hp:orgSz width="30" height="20"/>"#,
            r#"<hc:extent x="1" y="2"/></hp:ole>"#,
        );
        let xml = format!("<hp:container>{}{ole}</hp:container>", pic("image2", ""));
        let out = blank_missing_images(&xml, &known);
        assert_eq!(out.matches("<hp:rect ").count(), 2);
        assert!(out.contains(r#"<hc:pt2 x="30" y="20"/>"#));
        assert!(!out.contains("binaryItemIDRef") && out.ends_with("</hp:rect></hp:container>"));
    }

    #[test]
    fn image_fills_and_bullets() {
        let fill = |brush: &str| format!("<hh:borderFill><hc:fillBrush>{brush}</hc:fillBrush></hh:borderFill>");
        let image = |id: &str| format!(r#"<hc:imgBrush mode="TILE"><hc:img binaryItemIDRef="{id}"/></hc:imgBrush>"#);
        let colour = r##"<hc:winBrush faceColor="#FFFFFF"/>"##;
        let bullet = r#"<hh:bullet id="1" char="-" useImage="1"><hc:img binaryItemIDRef="image2"/><hh:paraHead level="0"/></hh:bullet>"#;
        let xml = [fill(&image("image1")), fill(colour), fill(&image("image2")), bullet.into()].concat();
        assert_eq!(blank_missing_images(&xml, &known), [
            fill(&image("image1")),
            fill(colour),
            "<hh:borderFill></hh:borderFill>".into(),
            r#"<hh:bullet id="1" char="-" useImage="0"><hh:paraHead level="0"/></hh:bullet>"#.into(),
        ]
        .concat());
    }

    #[test]
    fn broken_xml_is_left_alone() {
        let xml = r#"<hp:pic id="1"><hc:img binaryItemIDRef="image2"/>"#;
        assert_eq!(blank_missing_images(xml, &known), xml);
    }
}
