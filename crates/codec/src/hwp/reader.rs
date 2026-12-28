//! HWP5 reader. Two-pass: FileHeader first (its `compressed` flag gates
//! DocInfo/BodyText decompression), then the rest. DocInfo and each
//! `/BodyText/Section{N}` stream flow into typed IR slots; remaining
//! streams stay in `IrDocument::unknown_streams` for verbatim round-trip.

use hwp_transpiler_core::ir::{BinaryEntry, DocInfo, FontFace, IrDocument, IrError, Reader};
use std::io::{Cursor, Read};

use super::streams;

#[derive(Default)]
pub struct HwpReader;

impl Reader for HwpReader {
    fn read(&mut self, input: &[u8]) -> Result<IrDocument, IrError> {
        let owned = input.to_vec();
        let mut comp = cfb::CompoundFile::open(Cursor::new(owned))
            .map_err(|e| IrError::Invalid(format!("open OLE compound: {e}")))?;

        let mut doc = IrDocument::default();

        // Pass 1: /FileHeader — `compressed` flag gates DocInfo/BodyText.
        let header_bytes = read_stream(&mut comp, streams::file_header::STREAM_NAME)?;
        doc.header = streams::file_header::parse(&header_bytes)?;
        let compressed = doc.header.compressed();

        // Pass 2: everything else.
        let mut stream_paths: Vec<String> = comp
            .walk()
            .filter(|e| e.is_stream())
            .map(|e| e.path().to_string_lossy().into_owned())
            .filter(|p| p != streams::file_header::STREAM_NAME)
            .collect();

        // Stable ordering for /BodyText/Section{N}: numeric, not lexical.
        stream_paths.sort_by(|a, b| {
            let a_idx = streams::body_text::section_index_of(a);
            let b_idx = streams::body_text::section_index_of(b);
            match (a_idx, b_idx) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Greater,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (None, None) => a.cmp(b),
            }
        });

        for path in stream_paths {
            let bytes = read_stream(&mut comp, &path)?;

            if path == streams::doc_info::STREAM_NAME {
                let records = if compressed {
                    streams::doc_info::parse(&bytes)?
                } else {
                    streams::record::parse_all(&bytes)?
                };
                doc.doc_info.raw_records = records;
                doc.doc_info.stream_bytes = Some(bytes);
                populate_typed_views(&mut doc.doc_info)?;
                continue;
            }

            if streams::body_text::section_index_of(&path).is_some() {
                let section = streams::body_text::parse_section(&bytes, compressed)?;
                doc.sections.push(section);
                continue;
            }

            if let Some(id) = bin_data_id_from_path(&path) {
                let mime = mime_from_id(&id).map(String::from);
                // HWP5 compresses `/BinData/*` streams with raw
                // DEFLATE when the FileHeader `compressed` flag is
                // set (same framing DocInfo / BodyText use). If we
                // hand the compressed bytes back to callers that
                // expect raw PNG / JPEG / etc, images render as
                // scrambled base64 in the HTML preview. Decompress
                // and verify the first bytes look like a known image
                // magic; fall back to the raw bytes when the stream
                // was stored uncompressed (some writers override via
                // the per-BinData compression hint even when the
                // file header says compressed).
                let payload = resolve_bin_data_bytes(bytes, compressed);
                doc.bin_data.push(BinaryEntry { id, mime, bytes: payload });
                continue;
            }

            doc.unknown_streams.insert(path, bytes);
        }
        super::objects::size_pictures(&mut doc.sections, &doc.bin_data);

        Ok(doc)
    }
}

/// Crack open the DocInfo record stream into typed IR views. Kept separate
/// from record parsing so it can be re-run after mutations without re-reading.
fn populate_typed_views(info: &mut DocInfo) -> Result<(), IrError> {
    populate_document_properties(info)?;
    populate_font_faces(info)?;
    populate_bin_data(info)?;
    populate_border_fills(info)?;
    populate_char_shapes(info)?;
    populate_para_shapes(info)?;
    populate_styles(info)?;
    Ok(())
}

fn populate_bin_data(info: &mut DocInfo) -> Result<(), IrError> {
    info.bin_data = info
        .raw_records
        .iter()
        .filter(|r| r.tag == streams::doc_info::tag::BIN_DATA)
        .map(streams::bin_data::parse)
        .collect::<Result<_, _>>()?;
    Ok(())
}

/// Decide what the caller actually wants in `BinaryEntry.bytes`.
/// When the file-header compressed flag is off, the stream is stored
/// as the literal image (PNG / JPG / BMP / ...) — return as-is.
/// When compressed is on, HWP5 writes raw-DEFLATE-wrapped image
/// bytes; decompress and sanity-check the first few bytes against
/// known image magic. If the decompressed stream doesn't look like
/// an image (some writers override the compression hint at the
/// per-record level), fall through to the raw bytes so no data is
/// lost.
fn resolve_bin_data_bytes(bytes: Vec<u8>, compressed: bool) -> Vec<u8> {
    if !compressed {
        return bytes;
    }
    match streams::doc_info::decompress(&bytes) {
        Ok(decompressed) if looks_like_image(&decompressed) => decompressed,
        _ => bytes,
    }
}

/// Sniff the first bytes for the handful of image formats HWP5 ever
/// stores in `/BinData/`. Intentionally conservative — a file whose
/// magic doesn't match here stays on the raw bytes path so we can't
/// silently corrupt a format we haven't learned yet.
fn looks_like_image(b: &[u8]) -> bool {
    if b.len() < 4 {
        return false;
    }
    b.starts_with(&[0x89, b'P', b'N', b'G']) // PNG
        || b.starts_with(&[0xFF, 0xD8, 0xFF]) // JPEG
        || b.starts_with(b"GIF8")             // GIF87a / GIF89a
        || b.starts_with(b"BM")               // BMP
        || b.starts_with(&[0x49, 0x49, 0x2A, 0x00]) // TIFF (little-endian)
        || b.starts_with(&[0x4D, 0x4D, 0x00, 0x2A]) // TIFF (big-endian)
        || b.starts_with(b"RIFF")             // WEBP container
        || b.starts_with(b"<svg")             // SVG
        || b.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) // WMF
        || b.starts_with(&[0x01, 0x00, 0x00, 0x00]) // EMF
}

/// `/BinData/BIN0001.png` → `Some("BIN0001.png")`. Anything else → `None`.
/// Used to peel `/BinData/*` storage members out of the generic
/// `unknown_streams` bucket and into the typed `bin_data` list.
fn bin_data_id_from_path(path: &str) -> Option<String> {
    const PREFIX: &str = "/BinData/";
    let rest = path.strip_prefix(PREFIX)?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest.to_owned())
}

/// Best-effort MIME guess from a `/BinData/<id>` filename's extension.
/// Covers the formats hwp.exe actually embeds (PNG/JPEG dominant, plus
/// the legacy WMF/EMF vector formats and a handful of others). Returns
/// `None` for unknown or extension-less ids — caller's responsibility to
/// decide what to do (Phase-2 markdown export will fall back to a
/// generic `application/octet-stream` for `<img>` rendering).
fn mime_from_id(id: &str) -> Option<&'static str> {
    let ext = id.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "wmf" => "image/wmf",
        "emf" => "image/emf",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{bin_data_id_from_path, mime_from_id};

    #[test]
    fn mime_from_known_extensions() {
        assert_eq!(mime_from_id("BIN0001.png"), Some("image/png"));
        assert_eq!(mime_from_id("BIN0002.JPG"), Some("image/jpeg")); // case-insensitive
        assert_eq!(mime_from_id("BIN0003.jpeg"), Some("image/jpeg"));
        assert_eq!(mime_from_id("BIN0004.bmp"), Some("image/bmp"));
        assert_eq!(mime_from_id("BIN0005.wmf"), Some("image/wmf"));
        assert_eq!(mime_from_id("BIN0006.emf"), Some("image/emf"));
    }

    #[test]
    fn mime_unknown_extension_returns_none() {
        assert_eq!(mime_from_id("BIN0001.ole"), None);
        assert_eq!(mime_from_id("BIN0001.xyz"), None);
        assert_eq!(mime_from_id("BIN0001"), None); // no extension
        assert_eq!(mime_from_id(""), None);
    }

    #[test]
    fn bin_data_id_strips_prefix_and_rejects_subpaths() {
        assert_eq!(
            bin_data_id_from_path("/BinData/BIN0001.png"),
            Some("BIN0001.png".into())
        );
        assert_eq!(bin_data_id_from_path("/BinData/"), None); // empty
        assert_eq!(bin_data_id_from_path("/BinData/sub/x.png"), None); // nested
        assert_eq!(bin_data_id_from_path("/Other/BIN0001.png"), None); // wrong prefix
        assert_eq!(bin_data_id_from_path("/DocInfo"), None);
    }
}

fn populate_document_properties(info: &mut DocInfo) -> Result<(), IrError> {
    if let Some(rec) = info
        .raw_records
        .iter()
        .find(|r| r.tag == streams::doc_info::tag::DOCUMENT_PROPERTIES)
    {
        info.properties = streams::document_properties::parse(rec)?;
    }
    Ok(())
}

/// HWP5 border-fill ids are 1-based (id 0 = "none"), so slot 0 is a
/// default placeholder and `border_fills[id]` is a direct lookup — the
/// same layout the HWPX reader produces. Without the pad every
/// `borderFillIDRef` written to HWPX resolved to the next record.
fn populate_border_fills(info: &mut DocInfo) -> Result<(), IrError> {
    let mut fills = vec![hwp_transpiler_core::ir::BorderFill::default()];
    for rec in info
        .raw_records
        .iter()
        .filter(|r| r.tag == streams::doc_info::tag::BORDER_FILL)
    {
        fills.push(streams::border_fill::parse(rec)?);
    }
    info.border_fills = fills;
    Ok(())
}

fn populate_char_shapes(info: &mut DocInfo) -> Result<(), IrError> {
    info.char_shapes = info
        .raw_records
        .iter()
        .filter(|r| r.tag == streams::doc_info::tag::CHAR_SHAPE)
        .map(streams::char_shape::parse)
        .collect::<Result<_, _>>()?;
    Ok(())
}

fn populate_para_shapes(info: &mut DocInfo) -> Result<(), IrError> {
    info.para_shapes = info
        .raw_records
        .iter()
        .filter(|r| r.tag == streams::doc_info::tag::PARA_SHAPE)
        .map(streams::para_shape::parse)
        .collect::<Result<_, _>>()?;
    Ok(())
}

fn populate_styles(info: &mut DocInfo) -> Result<(), IrError> {
    info.styles = info
        .raw_records
        .iter()
        .filter(|r| r.tag == streams::doc_info::tag::STYLE)
        .map(streams::style::parse)
        .collect::<Result<_, _>>()?;
    Ok(())
}

fn populate_font_faces(info: &mut DocInfo) -> Result<(), IrError> {
    let id_map = info
        .raw_records
        .iter()
        .find(|r| r.tag == streams::doc_info::tag::ID_MAPPINGS)
        .map(streams::id_mappings::parse)
        .transpose()?;
    let Some(id_map) = id_map else { return Ok(()); };

    let mut face_iter = info
        .raw_records
        .iter()
        .filter(|r| r.tag == streams::doc_info::tag::FACE_NAME);

    let take = |iter: &mut dyn Iterator<Item = &hwp_transpiler_core::ir::Record>,
                n: u32,
                slot: &str|
     -> Result<Vec<FontFace>, IrError> {
        (0..n)
            .map(|i| {
                let r = iter.next().ok_or_else(|| {
                    IrError::Invalid(format!(
                        "IdMappings claims {n} faces in slot '{slot}' but raw_records exhausted at index {i}"
                    ))
                })?;
                streams::face_name::parse(r)
            })
            .collect()
    };

    info.font_faces.hangul = take(&mut face_iter, id_map.fonts[0], "hangul")?;
    info.font_faces.latin = take(&mut face_iter, id_map.fonts[1], "latin")?;
    info.font_faces.hanja = take(&mut face_iter, id_map.fonts[2], "hanja")?;
    info.font_faces.japanese = take(&mut face_iter, id_map.fonts[3], "japanese")?;
    info.font_faces.other = take(&mut face_iter, id_map.fonts[4], "other")?;
    info.font_faces.symbol = take(&mut face_iter, id_map.fonts[5], "symbol")?;
    info.font_faces.user = take(&mut face_iter, id_map.fonts[6], "user")?;
    Ok(())
}

fn read_stream(
    comp: &mut cfb::CompoundFile<Cursor<Vec<u8>>>,
    path: &str,
) -> Result<Vec<u8>, IrError> {
    let mut s = comp
        .open_stream(path)
        .map_err(|e| IrError::Invalid(format!("open stream {path}: {e}")))?;
    let mut bytes = Vec::with_capacity(s.len() as usize);
    s.read_to_end(&mut bytes)?;
    Ok(bytes)
}
