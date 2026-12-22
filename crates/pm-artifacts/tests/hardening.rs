//! Edge cases on model-supplied input: no panics, no silent data loss, no overwrites.

use std::io::Read;

use pm_artifacts::*;
use serde_json::json;

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn opts() -> RenderOptions {
    RenderOptions::default()
}

fn zip_text(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut f = z.by_name(name).unwrap();
    let mut s = String::new();
    f.read_to_string(&mut s).unwrap();
    s
}

#[test]
fn ics_all_day_with_multibyte_input_is_an_error_not_a_panic() {
    for start in ["2026-12-2ş", "2026-12-ğğ", "ğğğğğğğğğğğğ", "İ"] {
        let spec = CalendarEventSpec { title: "Toplantı".into(), start: start.into(), all_day: true, ..Default::default() };
        assert!(ics::render_ics(&spec).is_err(), "{start}");
    }
    let spec = CalendarEventSpec { title: "Gün".into(), start: "2026-12-22T09:00".into(), all_day: true, ..Default::default() };
    let r = ics::render_ics(&spec).unwrap();
    assert!(String::from_utf8(r.bytes).unwrap().contains("DTSTART;VALUE=DATE:20261222"));
}

#[test]
fn filename_extension_strip_is_unicode_safe() {
    assert_eq!(util::sanitize_filename("İİİ.DOCX", "x", "docx"), "İİİ.docx");
    assert_eq!(util::sanitize_filename("Şİ.docx", "x", "docx"), "Şİ.docx");
    assert_eq!(util::sanitize_filename("İ", "x", "docx"), "İ.docx");
    assert_eq!(util::sanitize_filename("ab", "x", "docx"), "ab.docx");
}

#[test]
fn write_unique_never_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    let a = util::write_unique(tmp.path(), "rapor.pdf", b"one").unwrap();
    let b = util::write_unique(tmp.path(), "rapor.pdf", b"two").unwrap();
    assert_ne!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), b"one");
    assert_eq!(std::fs::read(&b).unwrap(), b"two");
    assert!(b.file_name().unwrap().to_string_lossy().contains("(2)"));

    // concurrent writers with the same name all land in distinct files
    let dir = tmp.path().to_path_buf();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let dir = dir.clone();
            std::thread::spawn(move || util::write_unique(&dir, "x.txt", format!("{i}").as_bytes()).unwrap())
        })
        .collect();
    let mut paths: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 8);
}

/// A valid PNG header declaring `w`x`h` (pixel data is never decoded for the size check).
fn png_with_dims(w: u32, h: u32) -> Vec<u8> {
    use base64::Engine;
    let mut png = base64::engine::general_purpose::STANDARD.decode(PNG_B64).unwrap();
    // IHDR data starts at byte 16 (8 signature + 4 length + 4 type)
    png[16..20].copy_from_slice(&w.to_be_bytes());
    png[20..24].copy_from_slice(&h.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&png[12..29]);
    png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    png
}

#[test]
fn huge_declared_image_dimensions_are_rejected() {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_with_dims(60_000, 60_000));
    let src = ImageSource { base64: Some(b64.clone()), path: None };
    let err = util::load_image(&src, &opts()).unwrap_err().to_string();
    assert!(err.contains("too large"), "{err}");
    let spec: DocumentSpec = serde_json::from_value(json!({"blocks":[{"type":"image","source":{"base64":b64}}]})).unwrap();
    assert!(pdf::render_pdf(&spec, &opts()).is_err());
    // the patched header itself is valid: small dimensions still load
    let ok = base64::engine::general_purpose::STANDARD.encode(png_with_dims(1, 1));
    assert!(util::load_image(&ImageSource { base64: Some(ok), path: None }, &opts()).is_ok());
}

#[test]
fn xlsx_merge_keeps_number_and_formula_types() {
    use calamine::{open_workbook_from_rs, Data, Reader, Xlsx};
    let spec: WorkbookSpec = serde_json::from_value(json!({
        "sheets": [{
            "name": "S",
            "header": false,
            "rows": [[42, null, null], ["=1+2", null, null], [{"value": "2026-12-21", "type": "date"}, null]],
            "merges": ["C1:A1", "A2:B2", "A3:B3"]
        }]
    }))
    .unwrap();
    let r = xlsx::render_xlsx(&spec, &opts()).unwrap();
    let mut wb: Xlsx<_> = open_workbook_from_rs(std::io::Cursor::new(r.bytes.clone())).unwrap();
    let range = wb.worksheet_range("S").unwrap();
    assert_eq!(range.get_value((0, 0)), Some(&Data::Float(42.0)), "merged number stays a number");
    assert!(matches!(range.get_value((2, 0)), Some(Data::DateTime(_)) | Some(Data::DateTimeIso(_))));
    let f = wb.worksheet_formula("S").unwrap();
    assert_eq!(f.get_value((1, 0)).map(|s| s.as_str()), Some("1+2"), "merged formula kept");

    let single: WorkbookSpec =
        serde_json::from_value(json!({"sheets": [{"name": "S", "rows": [["a"]], "merges": ["A1:A1"]}]})).unwrap();
    assert!(xlsx::render_xlsx(&single, &opts()).is_err());
}

#[test]
fn xlsx_sheet_name_truncation_drops_trailing_apostrophe() {
    let raw = format!("{}'x", "a".repeat(30)); // 31st char is an apostrophe
    let n = xlsx::unique_sheet_name(&raw, 0, &[]);
    assert!(!n.ends_with('\'') && n.chars().count() <= 31, "{n}");
    let spec = WorkbookSpec {
        sheets: vec![SheetSpec { name: raw.clone(), rows: vec![], ..Default::default() }, SheetSpec { name: raw, rows: vec![], ..Default::default() }],
        ..Default::default()
    };
    assert!(xlsx::render_xlsx(&spec, &opts()).is_ok());
}

#[test]
fn xlsx_huge_freeze_values_do_not_wrap() {
    let spec: WorkbookSpec =
        serde_json::from_value(json!({"sheets": [{"name": "S", "rows": [["a"]], "freeze_cols": 65537u32}]})).unwrap();
    // 65537 as u16 would wrap to 1; clamped it stays a (large) valid value
    let r = xlsx::render_xlsx(&spec, &opts()).unwrap();
    let sheet = zip_text(&r.bytes, "xl/worksheets/sheet1.xml");
    assert!(!sheet.contains("xSplit=\"1\""), "{sheet}");
}

#[test]
fn markdown_images_in_lists_headings_and_end_are_kept() {
    let md = "# T ![h](data:image/png;base64,AAAA)\n\n- item ![a](a.png)\n- two\n\n| x |\n|---|\n| ![t](t.png) |\n";
    let blocks = markdown::markdown_to_blocks(md);
    let imgs: Vec<_> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Image(i) => Some(i.alt.clone().unwrap_or_default()),
            _ => None,
        })
        .collect();
    assert_eq!(imgs, vec!["h", "a", "t"], "{blocks:?}");
    // image is placed after the block that contained it
    let pos = |pred: &dyn Fn(&Block) -> bool| blocks.iter().position(|b| pred(b)).unwrap();
    assert!(pos(&|b| matches!(b, Block::List { .. })) < pos(&|b| matches!(b, Block::Image(i) if i.alt.as_deref() == Some("a"))));
}

#[test]
fn markdown_loose_list_item_paragraphs_stay_separate() {
    let blocks = markdown::markdown_to_blocks("- first para\n\n  second para\n\n- next\n");
    let Block::List { items, .. } = &blocks[0] else { panic!("{blocks:?}") };
    assert_eq!(items.len(), 2);
    let (t, _) = items[0].parts();
    assert_eq!(t.plain(), "first para\nsecond para");
    assert_eq!(items[1].parts().0.plain(), "next");
}

#[test]
fn pptx_invalid_language_falls_back_to_valid_tag() {
    let spec: PresentationSpec = serde_json::from_value(json!({
        "title": "Deck", "language": "tr TR\"<x>",
        "slides": [{"layout": "content", "title": "A", "bullets": ["b"]}]
    }))
    .unwrap();
    let r = pptx::render_pptx(&spec, &opts()).unwrap();
    let slide = zip_text(&r.bytes, "ppt/slides/slide1.xml");
    roxmltree::Document::parse(&slide).unwrap();
    assert!(slide.contains("lang=\"en-US\""));
    let spec: PresentationSpec = serde_json::from_value(json!({
        "language": "tr_TR", "slides": [{"layout": "title", "title": "A"}]
    }))
    .unwrap();
    let r = pptx::render_pptx(&spec, &opts()).unwrap();
    assert!(zip_text(&r.bytes, "ppt/slides/slide1.xml").contains("lang=\"tr-TR\""));
}

#[test]
fn pdf_missing_glyph_extracts_as_question_mark() {
    // U+4E2D (CJK) is not in DejaVu Sans: drawn with the `?` glyph.
    let spec = DocumentSpec { markdown: Some("a\u{4E2D}b ve sonra soru? işareti".into()), ..Default::default() };
    let r = pdf::render_pdf(&spec, &opts()).unwrap();
    let doc = lopdf::Document::load_mem(&r.bytes).unwrap();
    let text = doc.extract_text(&[1]).unwrap_or_default();
    assert!(text.contains("soru?"), "{text}");
    assert!(!text.contains('\u{4E2D}'), "{text}");
}
