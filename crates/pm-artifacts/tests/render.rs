use std::collections::HashSet;
use std::io::Read;
use std::sync::Arc;

use pm_artifacts::*;
use pm_types::{AllowAll, EventSink, RiskLevel, ToolContext, ToolRegistry};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const TR: &str = "ğüşıöçİ ĞÜŞIÖÇ Türkçe karakterler: Işık, İstanbul, çağrı, öğrenci, şeker";

// 1x1 red PNG
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn opts() -> RenderOptions {
    RenderOptions::default()
}

fn zip_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
    let mut out = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        out.push((f.name().unwrap().to_string(), b));
    }
    out
}

fn entry<'a>(es: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    &es.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("missing part {name}")).1
}

fn text_of(es: &[(String, Vec<u8>)], name: &str) -> String {
    String::from_utf8(entry(es, name).to_vec()).unwrap()
}

/// Every .xml / .rels part must be well-formed.
fn assert_all_xml_parses(es: &[(String, Vec<u8>)]) {
    for (n, b) in es {
        if n.ends_with(".xml") || n.ends_with(".rels") {
            let s = std::str::from_utf8(b).unwrap_or_else(|_| panic!("{n} not utf8"));
            roxmltree::Document::parse(s).unwrap_or_else(|e| panic!("{n}: {e}"));
        }
    }
}

fn sample_doc() -> DocumentSpec {
    serde_json::from_value(json!({
        "title": "Aylık Rapor",
        "show_title": true,
        "author": "Zeki",
        "language": "tr-TR",
        "header": "Gizli — İç Kullanım",
        "footer": "Sayfa {page} / {pages}",
        "blocks": [
            {"type": "heading", "level": 1, "text": "Giriş"},
            {"type": "paragraph", "text": ["Bu ", {"text": "kalın", "bold": true}, " ve ", {"text": "eğik", "italic": true},
                " metin; bağlantı: ", {"text": "Polymind", "link": "https://example.com/tr"}, ". ", TR]},
            {"type": "heading", "level": 2, "text": "Maddeler"},
            {"type": "list", "ordered": false, "items": ["Birinci madde: ğüşıöçİ", {"text": "İç madde", "level": 1}, "Üçüncü"]},
            {"type": "list", "ordered": true, "items": ["Bir", "İki", "Üç"]},
            {"type": "table", "header": ["Ürün", "Adet", "Tutar (₺)"],
             "rows": [["Çay", "10", "125,50"], ["Şeker", "4", "80,00"], ["Öğütülmüş kahve", "2", "310,25"]],
             "caption": "Tablo 1: Satışlar"},
            {"type": "image", "source": {"base64": PNG_B64}, "width_px": 80, "caption": "Şekil 1"},
            {"type": "code", "text": "fn main() {\n    println!(\"merhaba ğüşıöçİ\");\n}"},
            {"type": "page_break"},
            {"type": "heading", "level": 1, "text": "Sonuç"},
            {"type": "paragraph", "text": "Bitti.", "align": "center"}
        ]
    }))
    .unwrap()
}

#[test]
fn docx_structure_and_turkish() {
    let spec = sample_doc();
    let r = docx::render_docx(&spec, &opts()).unwrap();
    assert_eq!(r.ext, "docx");
    let es = zip_entries(&r.bytes);
    assert_all_xml_parses(&es);
    let names: HashSet<_> = es.iter().map(|(n, _)| n.as_str()).collect();
    for req in [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/styles.xml",
        "word/numbering.xml",
        "word/_rels/document.xml.rels",
        "docProps/core.xml",
    ] {
        assert!(names.contains(req), "missing {req}");
    }
    assert!(names.iter().any(|n| n.starts_with("word/header")), "header part");
    assert!(names.iter().any(|n| n.starts_with("word/footer")), "footer part");
    assert!(names.iter().any(|n| n.starts_with("word/media/")), "image part");
    let doc = text_of(&es, "word/document.xml");
    assert!(doc.contains("ğüşıöçİ"), "turkish in body");
    assert!(doc.contains("Işık, İstanbul"));
    assert!(doc.contains("<w:tbl>"), "table");
    assert!(doc.contains("w:type=\"page\""), "page break");
    assert!(doc.contains("Heading1") && doc.contains("Heading2"));
    assert!(doc.contains("<w:numPr>"), "list numbering");
    assert!(doc.contains("<w:hyperlink"), "hyperlink");
    assert!(doc.contains("<w:b />") || doc.contains("<w:b/>"), "bold run");
    let rels = text_of(&es, "word/_rels/document.xml.rels");
    assert!(rels.contains("https://example.com/tr"));
    let core = text_of(&es, "docProps/core.xml");
    assert!(core.contains("Aylık Rapor") && core.contains("tr-TR"));
    let footer = es.iter().find(|(n, _)| n.starts_with("word/footer")).map(|(_, b)| String::from_utf8(b.clone()).unwrap()).unwrap();
    assert!(footer.contains("PAGE") && footer.contains("NUMPAGES"), "page fields: {footer}");
    let header = es.iter().find(|(n, _)| n.starts_with("word/header")).map(|(_, b)| String::from_utf8(b.clone()).unwrap()).unwrap();
    assert!(header.contains("İç Kullanım"));
}

#[test]
fn docx_from_markdown() {
    let md = format!(
        "# Başlık ğüşıöçİ\n\nMerhaba **dünya** ve *eğik* `kod` [site](https://example.com).\n\n- bir\n- iki\n  - iç\n\n1. a\n2. b\n\n| Ad | Değer |\n|---|---|\n| Şükrü | 1 |\n| Çağlar | 2 |\n\n```\nlet x = 1;\n```\n\n{TR}\n"
    );
    let spec = DocumentSpec { markdown: Some(md), ..Default::default() };
    let r = docx::render_docx(&spec, &opts()).unwrap();
    let es = zip_entries(&r.bytes);
    assert_all_xml_parses(&es);
    let doc = text_of(&es, "word/document.xml");
    assert!(doc.contains("Başlık ğüşıöçİ"));
    assert!(doc.contains("<w:tbl>"));
    assert!(doc.contains("Şükrü"));
    assert!(doc.contains("let x = 1;"));
    assert!(doc.contains("<w:hyperlink"));
    let blocks = markdown::markdown_to_blocks("a\n\n- x\n- y\n");
    assert!(matches!(blocks[1], Block::List { ordered: false, .. }));
}

fn pdf_text(bytes: &[u8]) -> (usize, String) {
    let doc = lopdf::Document::load_mem(bytes).expect("lopdf parses our pdf");
    let pages = doc.get_pages();
    let nums: Vec<u32> = pages.keys().copied().collect();
    let text = doc.extract_text(&nums).unwrap_or_default();
    (pages.len(), text)
}

#[test]
fn pdf_basic_turkish_and_structure() {
    let spec = sample_doc();
    let r = pdf::render_pdf(&spec, &opts()).unwrap();
    assert!(r.bytes.starts_with(b"%PDF-"));
    assert!(r.bytes.windows(5).rev().take(10).any(|w| w == b"%%EOF"));
    let (pages, text) = pdf_text(&r.bytes);
    assert!(pages >= 2, "page break gives >=2 pages, got {pages}");
    for needle in ["ğüşıöçİ", "Işık", "İstanbul", "Giriş", "Çay", "Şeker", "Öğütülmüş kahve", "Sayfa 1 / 2", "Sonuç"] {
        assert!(text.contains(needle), "pdf text missing {needle:?}; got: {text}");
    }
    // link annotation present
    let raw = String::from_utf8_lossy(&r.bytes);
    assert!(raw.contains("/URI (https://example.com/tr)"));
    assert!(raw.contains("/Subtype /Type0") && raw.contains("/ToUnicode"));
    // metadata
    let doc = lopdf::Document::load_mem(&r.bytes).unwrap();
    assert!(doc.trailer.get(b"Info").is_ok());
}

#[test]
fn pdf_long_content_paginates_and_wraps() {
    let mut blocks = Vec::new();
    for i in 0..120 {
        blocks.push(json!({"type":"paragraph","text": format!("Paragraf {i}: {TR} {TR} {TR}")}));
    }
    blocks.push(json!({"type":"paragraph","text":"A".repeat(400)})); // unbreakable word
    let rows: Vec<_> = (0..80).map(|i| json!([format!("Satır {i}"), "değer ğ".repeat(12), i.to_string()])).collect();
    blocks.push(json!({"type":"table","header":["Ad","Açıklama","No"],"rows":rows}));
    let spec: DocumentSpec = serde_json::from_value(json!({"title":"Uzun","blocks":blocks, "footer":"{page}/{pages}"})).unwrap();
    let r = pdf::render_pdf(&spec, &opts()).unwrap();
    let (pages, text) = pdf_text(&r.bytes);
    assert!(pages >= 5, "pages {pages}");
    assert!(text.contains("Paragraf 119"));
    assert!(text.split_whitespace().collect::<Vec<_>>().join(" ").contains("Satır 79"));
    // header row repeated on later table pages: "Açıklama" appears more than once
    assert!(text.matches("Açıklama").count() >= 2, "repeated table header");
}

#[test]
fn pdf_from_markdown_and_landscape() {
    let spec = DocumentSpec {
        markdown: Some(format!("# Rapor\n\n{TR}\n\n- madde **bir**\n- madde iki\n")),
        landscape: true,
        ..Default::default()
    };
    let r = pdf::render_pdf(&spec, &opts()).unwrap();
    let (_, text) = pdf_text(&r.bytes);
    assert!(text.contains("ğüşıöçİ") && text.contains("Rapor") && text.contains("madde"));
    let raw = String::from_utf8_lossy(&r.bytes);
    assert!(raw.contains("/MediaBox [0 0 841.89 595.28]"));
}

#[test]
fn pdf_images_png_and_jpeg() {
    use image::ImageEncoder;
    let mut jpeg = Vec::new();
    let img = image::RgbImage::from_fn(40, 20, |x, y| image::Rgb([(x * 6) as u8, (y * 12) as u8, 90]));
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).write_image(img.as_raw(), 40, 20, image::ExtendedColorType::Rgb8).unwrap();
    let b64 = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(&jpeg)
    };
    let spec: DocumentSpec = serde_json::from_value(json!({"blocks":[
        {"type":"image","source":{"base64":PNG_B64}},
        {"type":"image","source":{"base64": format!("data:image/jpeg;base64,{b64}")},"width_px":200,"caption":"jpeg"}
    ]}))
    .unwrap();
    let r = pdf::render_pdf(&spec, &opts()).unwrap();
    let raw = String::from_utf8_lossy(&r.bytes);
    assert!(raw.contains("/DCTDecode"));
    assert!(raw.contains("/Subtype /Image"));
    // also in docx
    let d = docx::render_docx(&spec, &opts()).unwrap();
    let es = zip_entries(&d.bytes);
    assert!(es.iter().filter(|(n, _)| n.starts_with("word/media/")).count() >= 2);
}

#[test]
fn bad_images_are_errors_not_panics() {
    let spec: DocumentSpec = serde_json::from_value(json!({"blocks":[{"type":"image","source":{"base64":"AAAA"}}]})).unwrap();
    assert!(docx::render_docx(&spec, &opts()).is_err());
    assert!(pdf::render_pdf(&spec, &opts()).is_err());
    let spec: DocumentSpec = serde_json::from_value(json!({"blocks":[{"type":"image","source":{"path":"../../etc/passwd"}}]})).unwrap();
    assert!(docx::render_docx(&spec, &opts()).is_err(), "paths rejected without base dir");
    let tmp = tempfile::tempdir().unwrap();
    assert!(docx::render_docx(&spec, &RenderOptions::with_base(tmp.path())).is_err());
}

#[test]
fn xlsx_roundtrip_with_calamine() {
    use calamine::{open_workbook_from_rs, Data, Reader, Xlsx};
    let spec: WorkbookSpec = serde_json::from_value(json!({
        "title": "Satışlar",
        "sheets": [
            {
                "name": "Özet: Q1/2026 [çok uzun bir sayfa adı 31 karakteri aşar]",
                "rows": [
                    ["Ürün", "Adet", "Fiyat", "Tutar", "Sipariş no", "Tarih"],
                    ["Çay", 10, 12.5, "=B2*C2", "00123", {"value": "2026-12-21", "type": "date"}],
                    ["Şeker", 4, {"value": 20.0, "format": "#,##0.00"}, {"formula": "=B3*C3", "result": 80.0}, "12345678901234567890", null],
                    ["Toplam", "=SUM(B2:B3)", null, "=SUM(D2:D3)", {"text": "=literal"}, true],
                    [{"value": "İstanbul ğüşıöçİ", "bold": true, "bg": "FFFF00", "color": "FF0000", "align": "center", "wrap": true, "border": true}]
                ],
                "column_widths": [18, 8],
                "freeze_rows": 1,
                "autofilter": true,
                "merges": ["A5:C5"],
                "charts": [{"type": "column", "title": "Adet", "categories": "A2:A3", "series": [{"name": "Adet", "values": "B2:B3"}], "anchor": "H2",
                            "x_axis_title": "Ürün", "y_axis_title": "Adet"},
                           {"type": "pie", "categories": "A2:A3", "series": [{"values": "D2:D3"}], "anchor": "H22"}]
            },
            {"name": "özet:q1/2026 [çok uzun bir sayfa adı 31 karakteri aşar]", "rows": [["a"]]},
            {"name": "Boş", "rows": []}
        ]
    }))
    .unwrap();
    let r = xlsx::render_xlsx(&spec, &opts()).unwrap();
    let es = zip_entries(&r.bytes);
    assert_all_xml_parses(&es);
    let names: HashSet<_> = es.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains("xl/workbook.xml") && names.contains("xl/worksheets/sheet1.xml"));
    assert!(names.contains("xl/charts/chart1.xml") && names.contains("xl/charts/chart2.xml"), "charts");
    let sheet1 = text_of(&es, "xl/worksheets/sheet1.xml");
    assert!(sheet1.contains("<pane") && sheet1.contains("frozen"), "freeze panes");
    assert!(sheet1.contains("autoFilter"));
    assert!(sheet1.contains("mergeCell"));

    let mut wb: Xlsx<_> = open_workbook_from_rs(std::io::Cursor::new(r.bytes.clone())).unwrap();
    let sheet_names = wb.sheet_names();
    assert_eq!(sheet_names.len(), 3);
    assert!(sheet_names.iter().all(|n| n.chars().count() <= 31), "{sheet_names:?}");
    assert!(sheet_names.iter().all(|n| !n.contains(['[', ']', ':', '/'])), "{sheet_names:?}");
    let uniq: HashSet<String> = sheet_names.iter().map(|n| n.to_lowercase()).collect();
    assert_eq!(uniq.len(), 3, "unique case-insensitive");
    let first = sheet_names[0].clone();
    let range = wb.worksheet_range(&first).unwrap();
    assert_eq!(range.get_value((0, 0)), Some(&Data::String("Ürün".into())));
    assert_eq!(range.get_value((1, 0)), Some(&Data::String("Çay".into())));
    assert_eq!(range.get_value((1, 1)), Some(&Data::Float(10.0)));
    assert_eq!(range.get_value((1, 2)), Some(&Data::Float(12.5)));
    assert_eq!(range.get_value((1, 4)), Some(&Data::String("00123".into())), "leading zeros preserved");
    assert_eq!(range.get_value((2, 4)), Some(&Data::String("12345678901234567890".into())), "long ids preserved");
    assert_eq!(range.get_value((3, 4)), Some(&Data::String("=literal".into())), "forced text");
    assert_eq!(range.get_value((3, 5)), Some(&Data::Bool(true)));
    assert!(matches!(range.get_value((1, 5)), Some(Data::DateTime(_)) | Some(Data::DateTimeIso(_))), "date typed: {:?}", range.get_value((1, 5)));
    assert_eq!(range.get_value((4, 0)), Some(&Data::String("İstanbul ğüşıöçİ".into())));
    let formulas = wb.worksheet_formula(&first).unwrap();
    assert_eq!(formulas.get_value((1, 3)).map(|s| s.as_str()), Some("B2*C2"));
    assert_eq!(formulas.get_value((3, 1)).map(|s| s.as_str()), Some("SUM(B2:B3)"));
    assert_eq!(formulas.get_value((2, 3)).map(|s| s.as_str()), Some("B3*C3"));
}

#[test]
fn xlsx_errors() {
    let spec = WorkbookSpec { sheets: vec![], ..Default::default() };
    assert!(xlsx::render_xlsx(&spec, &opts()).is_err());
    let spec: WorkbookSpec = serde_json::from_value(json!({"sheets":[{"name":"A","rows":[[{"value":"nope","type":"date"}]]}]})).unwrap();
    assert!(xlsx::render_xlsx(&spec, &opts()).is_err());
    let spec: WorkbookSpec = serde_json::from_value(json!({"sheets":[{"name":"A","rows":[[1]],"charts":[{"series":[{"values":"zz"}]}]}]})).unwrap();
    assert!(xlsx::render_xlsx(&spec, &opts()).is_err());
}

fn sample_deck() -> PresentationSpec {
    serde_json::from_value(json!({
        "title": "Çeyrek Sunumu",
        "author": "Zeki",
        "language": "tr-TR",
        "accent_color": "#0B6E4F",
        "slides": [
            {"layout": "title", "title": "Çeyrek Değerlendirmesi", "subtitle": "İstanbul — Işık Ltd. ğüşıöçİ", "notes": "Açılış konuşması.\nİkinci satır."},
            {"layout": "section", "title": "Bölüm 1: Özet", "subtitle": "Genel bakış"},
            {"layout": "content", "title": "Öne çıkanlar", "bullets": ["Satışlar %12 arttı", {"text": "İç madde: çağrı", "level": 1}, {"text": "Kalın madde", "bold": true}], "notes": "Konuşmacı notu"},
            {"layout": "content", "title": "Görselli", "bullets": ["Bir", "İki"], "image": {"base64": PNG_B64}},
            {"layout": "two_column", "title": "Karşılaştırma",
                "left": {"heading": "Önce", "bullets": ["A", "B"]}, "right": {"heading": "Sonra", "bullets": ["C", {"text":"D","level":1}], "image": {"base64": PNG_B64}}},
            {"layout": "image", "title": "Grafik", "image": {"base64": PNG_B64}, "caption": "Şekil: Büyüme"},
            {"layout": "image", "title": null, "image": {"base64": PNG_B64}},
            {"layout": "table", "title": "Tablo", "header": ["Bölge", "Satış"], "rows": [["Marmara", "100"], ["Ege & İç Anadolu", "80"]], "notes": "<tablo> & notlar"}
        ]
    }))
    .unwrap()
}

#[test]
fn pptx_package_is_valid() {
    let r = pptx::render_pptx(&sample_deck(), &opts()).unwrap();
    let es = zip_entries(&r.bytes);
    assert_eq!(es[0].0, "[Content_Types].xml", "content types first");
    assert_all_xml_parses(&es);
    let names: HashSet<String> = es.iter().map(|(n, _)| n.clone()).collect();

    // required parts
    for req in [
        "ppt/presentation.xml",
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/theme/theme1.xml",
        "ppt/notesMasters/notesMaster1.xml",
        "ppt/presProps.xml",
        "docProps/core.xml",
        "docProps/app.xml",
    ] {
        assert!(names.contains(req), "missing {req}");
    }
    for i in 1..=8 {
        assert!(names.contains(&format!("ppt/slides/slide{i}.xml")), "slide{i}");
        assert!(names.contains(&format!("ppt/slides/_rels/slide{i}.xml.rels")));
    }
    assert!(names.contains("ppt/notesSlides/notesSlide1.xml"));
    assert!(names.contains("ppt/notesSlides/notesSlide3.xml"));
    assert!(names.iter().filter(|n| n.starts_with("ppt/media/")).count() >= 4);

    // content types cover every part
    let ct = text_of(&es, "[Content_Types].xml");
    let ctd = roxmltree::Document::parse(&ct).unwrap();
    let mut defaults = HashSet::new();
    let mut overrides = HashSet::new();
    for n in ctd.descendants() {
        if n.has_tag_name("Default") {
            defaults.insert(n.attribute("Extension").unwrap().to_string());
        }
        if n.has_tag_name("Override") {
            overrides.insert(n.attribute("PartName").unwrap().to_string());
        }
    }
    for n in &names {
        if n == "[Content_Types].xml" {
            continue;
        }
        let ext = n.rsplit('.').next().unwrap();
        assert!(overrides.contains(&format!("/{n}")) || defaults.contains(ext), "no content type for {n}");
    }
    for o in &overrides {
        assert!(names.contains(o.trim_start_matches('/')), "override for missing part {o}");
    }

    // all relationship targets exist, and relationship ids referenced in slides resolve
    for (n, b) in &es {
        if !n.ends_with(".rels") {
            continue;
        }
        let base = if n == "_rels/.rels" {
            String::new()
        } else {
            let dir = n.trim_end_matches(|c| c != '/').trim_end_matches('/');
            dir.trim_end_matches("_rels").trim_end_matches('/').to_string()
        };
        let doc = roxmltree::Document::parse(std::str::from_utf8(b).unwrap()).unwrap();
        let mut ids = HashSet::new();
        for rel in doc.descendants().filter(|x| x.has_tag_name("Relationship")) {
            assert!(ids.insert(rel.attribute("Id").unwrap().to_string()), "dup rId in {n}");
            let target = rel.attribute("Target").unwrap();
            let mut parts: Vec<&str> = if base.is_empty() { vec![] } else { base.split('/').collect() };
            for seg in target.split('/') {
                match seg {
                    ".." => {
                        parts.pop();
                    }
                    "." | "" => {}
                    s => parts.push(s),
                }
            }
            let resolved = parts.join("/");
            assert!(names.contains(&resolved), "{n}: target {target} -> {resolved} missing");
        }
        // r:embed / r:id uses in the owning part exist
        if let Some(owner) = n.strip_suffix(".rels").map(|p| p.replacen("_rels/", "", 1)) {
            if let Some((_, ob)) = es.iter().find(|(pn, _)| *pn == owner) {
                let s = std::str::from_utf8(ob).unwrap();
                let d = roxmltree::Document::parse(s).unwrap();
                for node in d.descendants() {
                    for a in node.attributes() {
                        if a.namespace() == Some("http://schemas.openxmlformats.org/officeDocument/2006/relationships") {
                            assert!(ids.contains(a.value()), "{owner}: r:{} = {} not in rels", a.name(), a.value());
                        }
                    }
                }
            }
        }
    }

    // presentation lists 8 slides in order; unique shape ids per slide
    let pres = text_of(&es, "ppt/presentation.xml");
    assert_eq!(pres.matches("<p:sldId ").count(), 8);
    for i in 1..=8 {
        let s = text_of(&es, &format!("ppt/slides/slide{i}.xml"));
        let d = roxmltree::Document::parse(&s).unwrap();
        let mut seen = HashSet::new();
        for n in d.descendants().filter(|n| n.has_tag_name("cNvPr")) {
            assert!(seen.insert(n.attribute("id").unwrap().to_string()), "dup shape id on slide {i}");
        }
    }

    // content
    let s1 = text_of(&es, "ppt/slides/slide1.xml");
    assert!(s1.contains("Çeyrek Değerlendirmesi") && s1.contains("ğüşıöçİ") && s1.contains("lang=\"tr-TR\""));
    let s3 = text_of(&es, "ppt/slides/slide3.xml");
    assert!(s3.contains("lvl=\"1\"") && s3.contains("<a:buChar"), "bullet levels");
    let s8 = text_of(&es, "ppt/slides/slide8.xml");
    assert!(s8.contains("<a:tbl>") && s8.contains("Ege &amp; İç Anadolu"));
    let n1 = text_of(&es, "ppt/notesSlides/notesSlide1.xml");
    assert!(n1.contains("Açılış konuşması.") && n1.contains("İkinci satır."));
    let core = text_of(&es, "docProps/core.xml");
    assert!(core.contains("Çeyrek Sunumu"));
    // accent color applied (hash stripped, upper-cased)
    assert!(text_of(&es, "ppt/theme/theme1.xml").contains("0B6E4F"));
}

#[test]
fn pptx_errors() {
    let spec = PresentationSpec { slides: vec![], ..Default::default() };
    assert!(pptx::render_pptx(&spec, &opts()).is_err());
}

#[test]
fn ics_event() {
    let spec: CalendarEventSpec = serde_json::from_value(json!({
        "title": "Haftalık toplantı; ğüşıöçİ, gündem",
        "start": "2026-12-22T14:00:00+03:00",
        "duration_minutes": 45,
        "location": "Toplantı Odası İstanbul",
        "description": "Gündem:\n1) Satışlar\n2) Çeşitli " .to_string() + &"uzun satır ".repeat(20),
        "attendees": [{"email": "ali@example.com", "name": "Ali Yılmaz"}, {"email": "ayse@example.com", "optional": true}],
        "organizer_email": "zeki@example.com",
        "organizer_name": "Zeki Galip",
        "url": "https://teams.example.com/meet/1",
        "reminder_minutes": 15,
        "rrule": "FREQ=WEEKLY;COUNT=4",
        "timezone": "Europe/Istanbul"
    }))
    .unwrap();
    let r = ics::render_ics(&spec).unwrap();
    let s = String::from_utf8(r.bytes).unwrap();
    assert!(s.starts_with("BEGIN:VCALENDAR\r\n") && s.ends_with("END:VCALENDAR\r\n"));
    assert!(s.contains("DTSTART:20261222T110000Z"), "{s}");
    assert!(s.contains("DTEND:20261222T114500Z"));
    assert!(s.contains("METHOD:REQUEST"));
    assert!(s.contains("RRULE:FREQ=WEEKLY;COUNT=4"));
    assert!(s.contains("TRIGGER:-PT15M"));
    assert!(s.contains("ROLE=OPT-PARTICIPANT"));
    assert!(s.contains("ORGANIZER;CN=\"Zeki Galip\":mailto:zeki@example.com"));
    // unfold and check text escaping + Turkish
    let unfolded = s.replace("\r\n ", "");
    assert!(unfolded.contains("SUMMARY:Haftalık toplantı\\; ğüşıöçİ\\, gündem"), "{unfolded}");
    assert!(unfolded.contains("Gündem:\\n1) Satışlar"));
    for line in s.split("\r\n") {
        assert!(line.len() <= 75, "line too long ({}): {line}", line.len());
    }
    // all-day + floating
    let allday: CalendarEventSpec = serde_json::from_value(json!({"title":"Tatil","start":"2026-12-25","end":"2026-12-26","all_day":true})).unwrap();
    let s = String::from_utf8(ics::render_ics(&allday).unwrap().bytes).unwrap();
    assert!(s.contains("DTSTART;VALUE=DATE:20261225") && s.contains("DTEND;VALUE=DATE:20261227") && s.contains("METHOD:PUBLISH"));
    let local: CalendarEventSpec = serde_json::from_value(json!({"title":"x","start":"2026-12-22T14:00","timezone":"Europe/Istanbul"})).unwrap();
    let s = String::from_utf8(ics::render_ics(&local).unwrap().bytes).unwrap();
    assert!(s.contains("DTSTART:20261222T140000\r\n") && s.contains("DTEND:20261222T150000\r\n") && s.contains("X-WR-TIMEZONE:Europe/Istanbul"));
    // errors
    for bad in [
        json!({"title":"x","start":"yarın"}),
        json!({"title":"x","start":"2026-12-22T14:00","end":"2026-12-22T13:00"}),
        json!({"title":"x","start":"2026-12-22T14:00","attendees":[{"email":"bad\r\nBCC:evil@x.com"}]}),
        json!({"title":"","start":"2026-12-22T14:00"}),
        json!({"title":"x","start":"2026-12-22T14:00","rrule":"FREQ=DAILY\r\nX:y"}),
    ] {
        let spec: CalendarEventSpec = serde_json::from_value(bad).unwrap();
        assert!(ics::render_ics(&spec).is_err());
    }
}

#[test]
fn eml_draft() {
    use base64::Engine;
    let spec: EmailDraftSpec = serde_json::from_value(json!({
        "from": "Zeki Galip <zeki@example.com>",
        "to": ["ali@example.com", "Ayşe Çelik <ayse@example.com>"],
        "cc": ["cc@example.com"],
        "subject": "Haftalık özet: ğüşıöçİ — Türkçe konu başlığı",
        "body": format!("Merhaba,\n\n{TR}\n\nSaygılar"),
        "body_html": "<p>Merhaba <b>dünya</b> ğüşıöçİ</p>",
        "attachments": [{"filename": "rapor-özet.txt", "base64": base64::engine::general_purpose::STANDARD.encode("içerik ğ")}]
    }))
    .unwrap();
    let r = eml::render_eml(&spec, &opts()).unwrap();
    let s = String::from_utf8(r.bytes).unwrap();
    assert!(s.contains("X-Unsent: 1\r\n"));
    assert!(s.contains("To: ali@example.com, =?UTF-8?B?"), "{s}");
    assert!(s.contains("<ayse@example.com>"));
    assert!(s.contains("multipart/mixed") && s.contains("multipart/alternative"));
    // decode all base64 chunks and look for Turkish text
    let decoded: String = s
        .split("\r\n\r\n")
        .filter_map(|chunk| {
            let c: String = chunk.lines().take_while(|l| !l.starts_with("--")).filter(|l| !l.contains(':')).collect();
            base64::engine::general_purpose::STANDARD.decode(c.as_bytes()).ok().and_then(|b| String::from_utf8(b).ok())
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(decoded.contains("ğüşıöçİ"), "decoded: {decoded}");
    assert!(decoded.contains("<b>dünya</b>"));
    assert!(decoded.contains("içerik ğ"));
    // subject encoded-word decodes back
    let subj_start = s.find("Subject: ").unwrap() + 9;
    let subj_block: String = s[subj_start..].split("\r\nDate:").next().unwrap().replace("\r\n ", "");
    let mut subj = String::new();
    for w in subj_block.split("=?UTF-8?B?").skip(1) {
        let b = w.trim_end_matches("?=");
        subj.push_str(&String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b).unwrap()).unwrap());
    }
    assert_eq!(subj, "Haftalık özet: ğüşıöçİ — Türkçe konu başlığı");
    assert!(s.contains("filename*=UTF-8''rapor-%C3%B6zet.txt"));
    // header injection rejected
    for bad in [
        json!({"subject": "x\r\nBcc: evil@x.com"}),
        json!({"subject": "x", "to": ["a@b.com\r\nBcc: e@x.com"]}),
        json!({"subject": "x", "to": ["not an address"]}),
        json!({"subject": "x", "attachments": [{"filename": "a.txt", "path": "/etc/passwd"}]}),
    ] {
        let spec: EmailDraftSpec = serde_json::from_value(bad).unwrap();
        assert!(eml::render_eml(&spec, &opts()).is_err());
    }
    // minimal draft
    let min: EmailDraftSpec = serde_json::from_value(json!({"subject":"Merhaba","body":"ğ"})).unwrap();
    let s = String::from_utf8(eml::render_eml(&min, &opts()).unwrap().bytes).unwrap();
    assert!(s.contains("Subject: Merhaba") && s.contains("Content-Transfer-Encoding: base64"));
}

// ------------------------------------------------------------------- tools

fn ctx(cwd: &std::path::Path, read_only: bool) -> ToolContext {
    ToolContext {
        session_id: "s".into(),
        run_id: "r".into(),
        call_id: "c".into(),
        cwd: cwd.to_path_buf(),
        cancel: CancellationToken::new(),
        events: EventSink::noop(),
        permission: Arc::new(AllowAll),
        read_only,
    }
}

#[test]
fn tool_specs_and_schemas() {
    let reg = artifact_tools("artifacts");
    let specs = reg.specs();
    let names: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["create_document", "create_spreadsheet", "create_presentation", "create_pdf", "create_calendar_event", "create_email_draft"]
    );
    for s in &specs {
        assert_eq!(s.input_schema["type"], "object", "{}", s.name);
        assert!(s.input_schema["properties"].is_object(), "{}", s.name);
        assert!(!s.description.is_empty());
        serde_json::to_string(&s.input_schema).unwrap();
    }
    assert!(reg.get("create_pdf").is_some());
}

#[tokio::test]
async fn tools_write_files_and_report_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    let reg = artifact_tools("out");
    let c = ctx(cwd, false);

    let doc = reg.get("create_document").unwrap();
    let input = serde_json::to_value(sample_doc()).unwrap();
    assert_eq!(doc.risk(&input, cwd), RiskLevel::Write);
    assert!(doc.summarize(&input).contains("Aylık Rapor"));
    let out = doc.call(input.clone(), &c).await;
    assert!(!out.is_error, "{}", out.content);
    let path = out.metadata.as_ref().unwrap()["path"].as_str().unwrap().to_string();
    assert!(path.ends_with("Aylık Rapor.docx"), "{path}");
    assert!(std::path::Path::new(&path).starts_with(cwd.join("out")) || std::path::Path::new(&path).canonicalize().unwrap().starts_with(cwd.canonicalize().unwrap()));
    assert!(std::fs::metadata(&path).unwrap().len() > 1000);
    // second call does not overwrite
    let out2 = doc.call(input, &c).await;
    let path2 = out2.metadata.unwrap()["path"].as_str().unwrap().to_string();
    assert_ne!(path, path2);
    assert!(path2.contains("(2)"));

    let pdf = reg.get("create_pdf").unwrap();
    let out = pdf.call(serde_json::to_value(sample_doc()).unwrap(), &c).await;
    assert!(!out.is_error, "{}", out.content);
    let bytes = std::fs::read(out.metadata.unwrap()["path"].as_str().unwrap()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));

    let x = reg.get("create_spreadsheet").unwrap();
    let out = x.call(json!({"title":"Test","sheets":[{"name":"S","rows":[["a",1]]}]}), &c).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.contains("Created"));

    let p = reg.get("create_presentation").unwrap();
    let out = p.call(serde_json::to_value(sample_deck()).unwrap(), &c).await;
    assert!(!out.is_error, "{}", out.content);

    let cal = reg.get("create_calendar_event").unwrap();
    let out = cal.call(json!({"title":"Toplantı","start":"2026-12-22T14:00"}), &c).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out.metadata.unwrap()["path"].as_str().unwrap().ends_with("Toplantı.ics"));

    let em = reg.get("create_email_draft").unwrap();
    let out = em.call(json!({"subject":"Konu: önemli/acil","body":"x"}), &c).await;
    assert!(!out.is_error, "{}", out.content);
    let p = out.metadata.unwrap()["path"].as_str().unwrap().to_string();
    assert!(p.ends_with(".eml") && !p.contains("önemli/acil"));
    assert!(std::path::Path::new(&p).starts_with(cwd.join("out")) || p.contains("out"));
}

#[tokio::test]
async fn tools_are_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path();
    let reg = artifact_tools("out");
    let doc = reg.get("create_document").unwrap();

    // plan mode refuses
    let out = doc.call(json!({"blocks":[{"type":"paragraph","text":"x"}]}), &ctx(cwd, true)).await;
    assert!(out.is_error && out.content.contains("read-only"));

    // path traversal in filename stays inside out/
    let out = doc
        .call(json!({"filename":"../../evil/..\\x:name","blocks":[{"type":"paragraph","text":"x"}]}), &ctx(cwd, false))
        .await;
    assert!(!out.is_error, "{}", out.content);
    let p = std::path::PathBuf::from(out.metadata.unwrap()["path"].as_str().unwrap());
    assert_eq!(p.parent().unwrap().canonicalize().unwrap(), cwd.join("out").canonicalize().unwrap());
    assert!(!tmp.path().parent().unwrap().join("evil").exists());

    // bad input is a tool error, not a panic
    for bad in [json!({"blocks":"nope"}), json!(42), json!({"blocks":[{"type":"heading"}]}), json!({})] {
        let out = doc.call(bad, &ctx(cwd, false)).await;
        assert!(out.is_error);
    }
    // unknown field rejected (typo protection)
    let out = doc.call(json!({"blocks":[{"type":"paragraph","text":"x"}],"bogus":1}), &ctx(cwd, false)).await;
    assert!(out.is_error);

    // an output dir outside cwd is WriteExternal
    let outside = tempfile::tempdir().unwrap();
    let ext = artifact_tools(outside.path());
    let t = ext.get("create_pdf").unwrap();
    assert_eq!(t.risk(&json!({}), cwd), RiskLevel::WriteExternal);
    let t2 = reg.get("create_pdf").unwrap();
    assert_eq!(t2.risk(&json!({}), cwd), RiskLevel::Write);

    // image path outside cwd refused
    let secret = outside.path().join("a.png");
    std::fs::write(&secret, b"x").unwrap();
    let out = doc
        .call(json!({"blocks":[{"type":"image","source":{"path": secret.to_string_lossy()}}]}), &ctx(cwd, false))
        .await;
    assert!(out.is_error && out.content.contains("outside"), "{}", out.content);

    // cancelled
    let c = ctx(cwd, false);
    c.cancel.cancel();
    assert!(doc.call(json!({"blocks":[{"type":"paragraph","text":"x"}]}), &c).await.is_error);
}

#[test]
fn filename_sanitizer() {
    use pm_artifacts::util::sanitize_filename;
    assert_eq!(sanitize_filename("Rapor.docx", "x", "docx"), "Rapor.docx");
    assert_eq!(sanitize_filename("a/b\\c:d", "x", "pdf"), "a-b-c-d.pdf");
    assert_eq!(sanitize_filename("CON", "Belge", "pdf"), "Belge.pdf");
    assert_eq!(sanitize_filename("  ..  ", "", "pdf"), "document.pdf");
    assert_eq!(sanitize_filename("İğüşçö Çıktı", "x", "xlsx"), "İğüşçö Çıktı.xlsx");
    assert!(sanitize_filename(&"a".repeat(500), "x", "pdf").chars().count() <= 104);
}
