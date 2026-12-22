//! Second-pass edge cases: file-name limits, time zones, list numbering, line breaks, runaway
//! layout and non-ASCII links.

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

fn ics_text(spec: &CalendarEventSpec) -> String {
    String::from_utf8(ics::render_ics(spec).unwrap().bytes).unwrap()
}

fn doc_from(v: serde_json::Value) -> DocumentSpec {
    serde_json::from_value(v).unwrap()
}

// ------------------------------------------------------------------ file names

#[test]
fn long_multibyte_names_fit_the_file_system_limit() {
    for ch in ["😀", "漢", "ş"] {
        let name = util::sanitize_filename(&ch.repeat(300), "x", "docx");
        // room left for ` (9999)` and the extension within the 255-byte limit
        assert!(name.len() <= 210, "{ch}: {} bytes", name.len());
        assert!(name.ends_with(".docx"));
        assert!(name.trim_end_matches(".docx").chars().all(|c| c.to_string() == ch));
    }
    // a cut that lands on a dot or space does not leave it at the end
    let raw = format!("{}. .{}", "a".repeat(98), "b".repeat(50));
    let name = util::sanitize_filename(&raw, "x", "pdf");
    assert!(!name.trim_end_matches(".pdf").ends_with(['.', ' ']), "{name}");
}

#[test]
fn reserved_device_names_with_an_extension_are_replaced() {
    assert_eq!(util::sanitize_filename("con.backup", "Belge", "docx"), "Belge.docx");
    assert_eq!(util::sanitize_filename("LPT1.notes", "Belge", "pdf"), "Belge.pdf");
    assert_eq!(util::sanitize_filename("Console report", "x", "pdf"), "Console report.pdf");
}

#[test]
fn url_safe_base64_without_padding_decodes() {
    let bytes = b"\xfb\xff\xfe polymind";
    use base64::Engine;
    let s = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    assert_eq!(util::decode_base64(&s).unwrap(), bytes);
}

// ------------------------------------------------------------------ calendar

#[test]
fn offset_less_end_uses_the_start_offset() {
    let spec = CalendarEventSpec {
        title: "Toplantı".into(),
        start: "2026-12-22T14:00:00+03:00".into(),
        end: Some("2026-12-22T14:30".into()),
        ..Default::default()
    };
    let t = ics_text(&spec);
    assert!(t.contains("DTSTART:20261222T110000Z"), "{t}");
    // 14:30 on the same +03:00 clock, not 14:30 UTC
    assert!(t.contains("DTEND:20261222T113000Z"), "{t}");
}

#[test]
fn absolute_end_with_floating_start_is_rejected() {
    let spec = CalendarEventSpec {
        title: "x".into(),
        start: "2026-12-22T14:00".into(),
        end: Some("2026-12-22T15:00:00Z".into()),
        ..Default::default()
    };
    let e = ics::render_ics(&spec).unwrap_err().to_string();
    assert!(e.contains("offset"), "{e}");
}

#[test]
fn near_rfc3339_times_parse() {
    for (start, want) in [
        ("2026-12-22T14:00+03:00", "DTSTART:20261222T110000Z"),
        ("2026-12-22 14:00:00+03:00", "DTSTART:20261222T110000Z"),
        ("2026-12-22T14:00Z", "DTSTART:20261222T140000Z"),
        ("2026-12-22 14:00z", "DTSTART:20261222T140000Z"),
        ("2026-12-22T14:00:00+0300", "DTSTART:20261222T110000Z"),
        ("2026-12-22T14:00+03", "DTSTART:20261222T110000Z"),
        ("2026-12-22T14:00:00.5Z", "DTSTART:20261222T140000Z"),
        ("2026-12-22 14:00", "DTSTART:20261222T140000"),
    ] {
        let spec = CalendarEventSpec { title: "x".into(), start: start.into(), ..Default::default() };
        let t = ics_text(&spec);
        assert!(t.contains(&format!("{want}\r\n")), "{start}: {t}");
    }
}

#[test]
fn end_of_range_dates_are_errors_not_panics() {
    let spec = CalendarEventSpec {
        title: "x".into(),
        start: "+262142-12-31T23:59:00Z".into(),
        duration_minutes: Some(60 * 24 * 30),
        ..Default::default()
    };
    // either a parse error or an out-of-range error; never a panic
    let _ = ics::render_ics(&spec);
}

// ------------------------------------------------------------------ markdown

#[test]
fn code_block_inside_a_list_item_stays_in_place() {
    let md = "1. Install:\n\n   ```\n   cargo build\n   ```\n\n2. Run it\n";
    let blocks = markdown::markdown_to_blocks(md);
    assert_eq!(blocks.len(), 1, "{blocks:#?}");
    let Block::List { ordered, items } = &blocks[0] else { panic!("{blocks:#?}") };
    assert!(*ordered);
    assert_eq!(items.len(), 2);
    let (first, _) = items[0].parts();
    let runs = first.runs();
    assert!(runs.iter().any(|r| r.code && r.text == "cargo build"), "{runs:#?}");
    assert!(first.plain().starts_with("Install:\ncargo build"), "{:?}", first.plain());
    assert_eq!(items[1].parts().0.plain(), "Run it");
}

#[test]
fn br_in_table_cells_is_a_line_break() {
    let md = "| a | b |\n|---|---|\n| x<br>y | z<br/>w |\n";
    let blocks = markdown::markdown_to_blocks(md);
    let Block::Table(t) = &blocks[0] else { panic!("{blocks:#?}") };
    assert_eq!(t.rows[0][0].plain(), "x\ny");
    assert_eq!(t.rows[0][1].plain(), "z\nw");
}

// ------------------------------------------------------------------ docx

#[test]
fn each_ordered_list_restarts_at_one_in_word() {
    let spec = doc_from(json!({
        "title": "t",
        "blocks": [
            {"type": "list", "ordered": true, "items": ["a", "b"]},
            {"type": "paragraph", "text": "between"},
            {"type": "list", "ordered": true, "items": ["c", "d"]}
        ]
    }));
    let r = docx::render_docx(&spec, &opts()).unwrap();
    let numbering = zip_text(&r.bytes, "word/numbering.xml");
    roxmltree::Document::parse(&numbering).unwrap();
    // two ordered lists -> two num instances, each with a start override back to 1
    assert!(numbering.matches("startOverride").count() >= 2, "{numbering}");
}

#[test]
fn zero_image_width_means_natural_size() {
    let spec = doc_from(json!({
        "title": "t",
        "blocks": [{"type": "image", "source": {"base64": PNG_B64}, "width_px": 0}]
    }));
    let r = docx::render_docx(&spec, &opts()).unwrap();
    let xml = zip_text(&r.bytes, "word/document.xml");
    assert!(!xml.contains("cx=\"0\""), "zero-size picture");
    let p = pdf::render_pdf(&spec, &opts()).unwrap();
    let s = String::from_utf8_lossy(&p.bytes);
    assert!(!s.contains("q 0.00 0 0 0.00"), "zero-size picture in pdf");
}

// ------------------------------------------------------------------ pdf

#[test]
fn table_with_a_header_taller_than_a_page_finishes() {
    let long = "kelime ".repeat(1500);
    let spec = doc_from(json!({
        "title": "t",
        "blocks": [{"type": "table", "header": [long.clone(), long.clone(), long], "rows": [["a", "b", "c"], ["d", "e", "f"]]}]
    }));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(pdf::render_pdf(&spec, &RenderOptions::default()).map(|r| r.bytes));
    });
    let bytes = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("pdf layout did not finish").unwrap();
    let doc = lopdf::Document::load_mem(&bytes).unwrap();
    assert!(doc.get_pages().len() < 40, "{} pages", doc.get_pages().len());
}

#[test]
fn pdf_link_with_non_ascii_url_is_percent_encoded() {
    let spec = doc_from(json!({
        "title": "t",
        "blocks": [{"type": "paragraph", "text": [{"text": "İstanbul", "link": "https://tr.wikipedia.org/wiki/İstanbul"}]}]
    }));
    let r = pdf::render_pdf(&spec, &opts()).unwrap();
    let s = String::from_utf8_lossy(&r.bytes);
    assert!(s.contains("/URI (https://tr.wikipedia.org/wiki/%C4%B0stanbul)"), "link lost its non-ASCII part");
}

// ------------------------------------------------------------------ pptx

#[test]
fn pptx_line_breaks_become_a_br() {
    let spec: PresentationSpec = serde_json::from_value(json!({
        "title": "t",
        "slides": [
            {"layout": "content", "title": "Bir\nİki", "bullets": ["satır 1\nsatır 2", {"text": "a\r\nb", "level": 1}]},
            {"layout": "table", "title": "T", "header": ["h1\nh2"], "rows": [["x\ny"]]},
            {"layout": "image", "image": {"base64": PNG_B64}, "caption": "c1\nc2"}
        ]
    }))
    .unwrap();
    let r = pptx::render_pptx(&spec, &opts()).unwrap();
    for i in 1..=3 {
        let xml = zip_text(&r.bytes, &format!("ppt/slides/slide{i}.xml"));
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let brs = doc.descendants().filter(|n| n.tag_name().name() == "br").count();
        assert!(brs >= 1, "slide {i}: {xml}");
        for t in doc.descendants().filter(|n| n.tag_name().name() == "t") {
            assert!(!t.text().unwrap_or("").contains(['\n', '\r']), "slide {i}: raw newline in a:t");
        }
    }
}

// ------------------------------------------------------------------ xlsx

#[test]
fn chart_anchor_past_the_last_row_is_rejected() {
    assert_eq!(xlsx::parse_cell("A1048576"), Some((1_048_575, 0)));
    assert_eq!(xlsx::parse_cell("A1048577"), None);
    assert_eq!(xlsx::parse_cell("A99999999999"), None);
}

// ------------------------------------------------------------------ eml

#[test]
fn empty_attachment_name_gets_a_default() {
    let spec = EmailDraftSpec {
        subject: "s".into(),
        attachments: vec![EmailAttachment { filename: "  ".into(), base64: Some(PNG_B64.into()), ..Default::default() }],
        ..Default::default()
    };
    let r = eml::render_eml(&spec, &opts()).unwrap();
    let s = String::from_utf8(r.bytes).unwrap();
    assert!(s.contains("filename=\"attachment\""), "{s}");
}
