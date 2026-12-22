//! PPTX renderer: hand-written minimal-but-valid OOXML packaged with `zip`.
//!
//! Package layout: one slide master, five layouts (title, title+content, two content,
//! title only, section header), a theme, a notes master (+ theme) and one slide per spec slide
//! with optional notes slide and media.

use std::fmt::Write as _;
use std::io::Write as _;

use crate::spec::{Bullet, Column, ImageSource, PresentationSpec, SlideSpec};
use crate::util::{core_props_xml, load_image, valid_hex_color, xml_escape, ImgFormat, LoadedImage};
use crate::{ArtifactError, RenderOptions, Rendered, Result};

const W: i64 = 12_192_000;
const H: i64 = 6_858_000;
const MX: i64 = 609_600;
const CW: i64 = W - 2 * MX;

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const XML_DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

struct Part {
    name: String,
    data: Vec<u8>,
}

struct SlideOut {
    xml: String,
    /// (rId, type, target)
    rels: Vec<(String, &'static str, String)>,
    notes: Option<String>,
}

pub fn render_pptx(spec: &PresentationSpec, opts: &RenderOptions) -> Result<Rendered> {
    if spec.slides.is_empty() {
        return Err(ArtifactError::Invalid("presentation needs at least one slide".into()));
    }
    if spec.slides.len() > 500 {
        return Err(ArtifactError::Invalid("too many slides (max 500)".into()));
    }
    let accent = spec.accent_color.as_deref().and_then(valid_hex_color).unwrap_or_else(|| "1F4E79".into());
    // `lang` lands in `lang="..."` attributes typed as BCP-47 tags; anything else (spaces,
    // underscores, quotes) makes PowerPoint offer to repair the file.
    let lang = spec
        .language
        .as_deref()
        .map(|l| l.trim().replace('_', "-"))
        .filter(|l| {
            !l.is_empty()
                && l.len() <= 35
                && l.split('-').all(|p| !p.is_empty() && p.len() <= 8 && p.chars().all(|c| c.is_ascii_alphanumeric()))
        })
        .unwrap_or_else(|| "en-US".into());

    let mut media: Vec<(String, Vec<u8>, ImgFormat)> = Vec::new();
    let mut slides: Vec<SlideOut> = Vec::new();
    for s in &spec.slides {
        slides.push(build_slide(s, &accent, &lang, opts, &mut media)?);
    }
    let n = slides.len();
    let n_notes = slides.iter().filter(|s| s.notes.is_some()).count();

    let mut parts: Vec<Part> = Vec::new();
    let mut add = |name: &str, data: String| parts.push(Part { name: name.into(), data: data.into_bytes() });

    // ---- content types
    let mut ct = String::from(XML_DECL);
    ct.push_str("<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">");
    ct.push_str("<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>");
    ct.push_str("<Default Extension=\"xml\" ContentType=\"application/xml\"/>");
    ct.push_str("<Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>");
    let ov = |p: &str, t: &str| format!("<Override PartName=\"{p}\" ContentType=\"application/vnd.openxmlformats-officedocument.{t}+xml\"/>");
    ct.push_str(&ov("/ppt/presentation.xml", "presentationml.presentation.main"));
    ct.push_str(&ov("/ppt/slideMasters/slideMaster1.xml", "presentationml.slideMaster"));
    for i in 1..=5 {
        ct.push_str(&ov(&format!("/ppt/slideLayouts/slideLayout{i}.xml"), "presentationml.slideLayout"));
    }
    for i in 1..=n {
        ct.push_str(&ov(&format!("/ppt/slides/slide{i}.xml"), "presentationml.slide"));
    }
    let mut k = 0;
    for (i, s) in slides.iter().enumerate() {
        if s.notes.is_some() {
            k += 1;
            let _ = i;
            ct.push_str(&ov(&format!("/ppt/notesSlides/notesSlide{k}.xml"), "presentationml.notesSlide"));
        }
    }
    ct.push_str(&ov("/ppt/notesMasters/notesMaster1.xml", "presentationml.notesMaster"));
    ct.push_str(&ov("/ppt/theme/theme1.xml", "theme"));
    ct.push_str(&ov("/ppt/theme/theme2.xml", "theme"));
    ct.push_str(&ov("/ppt/presProps.xml", "presentationml.presProps"));
    ct.push_str(&ov("/ppt/viewProps.xml", "presentationml.viewProps"));
    ct.push_str(&ov("/ppt/tableStyles.xml", "presentationml.tableStyles"));
    ct.push_str("<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>");
    ct.push_str("<Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/>");
    ct.push_str("</Types>");
    add("[Content_Types].xml", ct);

    // ---- root rels
    add(
        "_rels/.rels",
        format!(
            "{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
<Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" Target=\"docProps/app.xml\"/>\
</Relationships>"
        ),
    );
    add("docProps/core.xml", core_props_xml(&spec.title, spec.author.as_deref().unwrap_or("Polymind"), &lang));
    add(
        "docProps/app.xml",
        format!(
            "{XML_DECL}<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\"><TotalTime>0</TotalTime><Application>Polymind</Application><PresentationFormat>Widescreen</PresentationFormat><Slides>{n}</Slides><Notes>{n_notes}</Notes></Properties>"
        ),
    );

    // ---- presentation
    let mut pres = format!("{XML_DECL}<p:presentation {NS} saveSubsetFonts=\"1\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>");
    pres.push_str("<p:notesMasterIdLst><p:notesMasterId r:id=\"rId2\"/></p:notesMasterIdLst><p:sldIdLst>");
    for i in 1..=n {
        let _ = write!(pres, "<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 255 + i, 10 + i);
    }
    let _ = write!(
        pres,
        "</p:sldIdLst><p:sldSz cx=\"{W}\" cy=\"{H}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/>\
<p:defaultTextStyle><a:defPPr><a:defRPr lang=\"{lang}\"/></a:defPPr></p:defaultTextStyle></p:presentation>"
    );
    add("ppt/presentation.xml", pres);
    let mut prels = format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    let rt = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let _ = write!(prels, "<Relationship Id=\"rId1\" Type=\"{rt}/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>");
    let _ = write!(prels, "<Relationship Id=\"rId2\" Type=\"{rt}/notesMaster\" Target=\"notesMasters/notesMaster1.xml\"/>");
    let _ = write!(prels, "<Relationship Id=\"rId3\" Type=\"{rt}/theme\" Target=\"theme/theme1.xml\"/>");
    let _ = write!(prels, "<Relationship Id=\"rId4\" Type=\"{rt}/presProps\" Target=\"presProps.xml\"/>");
    let _ = write!(prels, "<Relationship Id=\"rId5\" Type=\"{rt}/viewProps\" Target=\"viewProps.xml\"/>");
    let _ = write!(prels, "<Relationship Id=\"rId6\" Type=\"{rt}/tableStyles\" Target=\"tableStyles.xml\"/>");
    for i in 1..=n {
        let _ = write!(prels, "<Relationship Id=\"rId{}\" Type=\"{rt}/slide\" Target=\"slides/slide{i}.xml\"/>", 10 + i);
    }
    prels.push_str("</Relationships>");
    add("ppt/_rels/presentation.xml.rels", prels);
    add("ppt/presProps.xml", format!("{XML_DECL}<p:presentationPr {NS}/>"));
    add("ppt/viewProps.xml", format!("{XML_DECL}<p:viewPr {NS}><p:normalViewPr><p:restoredLeft sz=\"15620\"/><p:restoredTop sz=\"94660\"/></p:normalViewPr><p:gridSpacing cx=\"76200\" cy=\"76200\"/></p:viewPr>"));
    add(
        "ppt/tableStyles.xml",
        format!("{XML_DECL}<a:tblStyleLst xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" def=\"{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}\"/>"),
    );
    add("ppt/theme/theme1.xml", theme_xml(&accent));
    add("ppt/theme/theme2.xml", theme_xml(&accent));

    // ---- master + layouts
    add("ppt/slideMasters/slideMaster1.xml", master_xml(&accent, &lang));
    let mut mrels = format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    for i in 1..=5 {
        let _ = write!(mrels, "<Relationship Id=\"rId{i}\" Type=\"{rt}/slideLayout\" Target=\"../slideLayouts/slideLayout{i}.xml\"/>");
    }
    let _ = write!(mrels, "<Relationship Id=\"rId6\" Type=\"{rt}/theme\" Target=\"../theme/theme1.xml\"/></Relationships>");
    add("ppt/slideMasters/_rels/slideMaster1.xml.rels", mrels);
    let layouts = [
        ("title", "Title Slide", "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"ctrTitle\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Subtitle\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"subTitle\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>"),
        ("obj", "Title and Content", "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>"),
        ("twoObj", "Two Content", "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Left\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph sz=\"half\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"609600\" y=\"1600200\"/><a:ext cx=\"5334000\" cy=\"4525000\"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"4\" name=\"Right\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph sz=\"half\" idx=\"2\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"6248400\" y=\"1600200\"/><a:ext cx=\"5334000\" cy=\"4525000\"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>"),
        ("titleOnly", "Title Only", "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>"),
        ("secHead", "Section Header", "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Text\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>"),
    ];
    for (i, (ty, name, shapes)) in layouts.iter().enumerate() {
        let i = i + 1;
        add(
            &format!("ppt/slideLayouts/slideLayout{i}.xml"),
            format!(
                "{XML_DECL}<p:sldLayout {NS} type=\"{ty}\" preserve=\"1\"><p:cSld name=\"{name}\"><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"
            ),
        );
        add(
            &format!("ppt/slideLayouts/_rels/slideLayout{i}.xml.rels"),
            format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{rt}/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>"),
        );
    }

    // ---- notes master
    add("ppt/notesMasters/notesMaster1.xml", notes_master_xml());
    add(
        "ppt/notesMasters/_rels/notesMaster1.xml.rels",
        format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{rt}/theme\" Target=\"../theme/theme2.xml\"/></Relationships>"),
    );

    // ---- slides + notes
    let mut note_no = 0;
    for (i, s) in slides.iter().enumerate() {
        let idx = i + 1;
        add(&format!("ppt/slides/slide{idx}.xml"), s.xml.clone());
        let mut rels = format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
        for (id, ty, target) in &s.rels {
            let _ = write!(rels, "<Relationship Id=\"{id}\" Type=\"{rt}/{ty}\" Target=\"{target}\"/>");
        }
        if let Some(text) = &s.notes {
            note_no += 1;
            let _ = write!(rels, "<Relationship Id=\"rIdN\" Type=\"{rt}/notesSlide\" Target=\"../notesSlides/notesSlide{note_no}.xml\"/>");
            add(&format!("ppt/notesSlides/notesSlide{note_no}.xml"), notes_slide_xml(text, &lang));
            add(
                &format!("ppt/notesSlides/_rels/notesSlide{note_no}.xml.rels"),
                format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{rt}/notesMaster\" Target=\"../notesMasters/notesMaster1.xml\"/><Relationship Id=\"rId2\" Type=\"{rt}/slide\" Target=\"../slides/slide{idx}.xml\"/></Relationships>"),
            );
        }
        rels.push_str("</Relationships>");
        add(&format!("ppt/slides/_rels/slide{idx}.xml.rels"), rels);
    }

    // ---- write zip
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let zopt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // [Content_Types].xml must come first for strict readers
    for p in &parts {
        zw.start_file(&p.name, zopt).map_err(|e| ArtifactError::Render(format!("zip: {e}")))?;
        zw.write_all(&p.data).map_err(|e| ArtifactError::Render(e.to_string()))?;
    }
    for (name, data, _) in &media {
        zw.start_file(format!("ppt/media/{name}"), zopt).map_err(|e| ArtifactError::Render(format!("zip: {e}")))?;
        zw.write_all(data).map_err(|e| ArtifactError::Render(e.to_string()))?;
    }
    let bytes = zw.finish().map_err(|e| ArtifactError::Render(format!("zip: {e}")))?.into_inner();
    Ok(Rendered {
        bytes,
        ext: "pptx",
        summary: format!("PowerPoint presentation, {n} slides, {n_notes} with speaker notes, {} images", media.len()),
    })
}

// ------------------------------------------------------------------ slides

struct Ids {
    next: u32,
}
impl Ids {
    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next
    }
}

fn run(text: &str, size: i64, bold: bool, color: &str, lang: &str) -> String {
    let rpr = format!(
        "<a:rPr lang=\"{lang}\" sz=\"{size}\" b=\"{}\" dirty=\"0\"><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill></a:rPr>",
        bold as u8
    );
    runs_with_breaks(text, &rpr)
}

/// Text runs with `<a:br>` for each line break: a raw newline inside `<a:t>` is not a line
/// break in PowerPoint, so multi-line bullets / cells / captions would run together.
fn runs_with_breaks(text: &str, rpr: &str) -> String {
    let text = text.replace("\r\n", "\n").replace(['\r', '\u{0B}'], "\n");
    let mut out = String::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            let _ = write!(out, "<a:br>{rpr}</a:br>");
        }
        if !line.is_empty() {
            let _ = write!(out, "<a:r>{rpr}<a:t>{}</a:t></a:r>", xml_escape(line));
        }
    }
    out
}

fn xfrm(x: i64, y: i64, w: i64, h: i64) -> String {
    format!("<a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></a:xfrm>")
}

#[allow(clippy::too_many_arguments)] // flat shape geometry and text parameters, mirrors the OOXML attributes
fn title_shape(ids: &mut Ids, text: &str, color: &str, lang: &str, ph: &str, x: i64, y: i64, w: i64, h: i64, size: i64, anchor: &str, algn: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph {ph}/></p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr anchor=\"{anchor}\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn=\"{algn}\"/>{}</a:p></p:txBody></p:sp>",
        ids.id(),
        xfrm(x, y, w, h),
        run(text, size, true, color, lang)
    )
}

/// Pick a body font size (hundredths of a point) so the text roughly fits the box.
fn fit_size(items: &[(String, u8)], w_emu: i64, h_emu: i64) -> i64 {
    for sz in [2800i64, 2400, 2000, 1800, 1600, 1400, 1200] {
        let pt = sz as f64 / 100.0;
        let w_pt = w_emu as f64 / 12700.0 - 36.0;
        let h_pt = h_emu as f64 / 12700.0 - 14.0;
        let char_w = pt * 0.5;
        let mut lines = 0.0;
        for (t, lvl) in items {
            let avail = (w_pt - 27.0 * (*lvl as f64 + 1.0)).max(40.0);
            let per_line = (avail / char_w).max(8.0);
            lines += (t.chars().count() as f64 / per_line).ceil().max(1.0) * pt * 1.2 + pt * 0.45;
        }
        if lines <= h_pt {
            return sz;
        }
    }
    1100
}

#[allow(clippy::too_many_arguments)] // flat shape geometry and text parameters, mirrors the OOXML attributes
fn body_shape(ids: &mut Ids, name: &str, ph: &str, items: &[(String, u8, bool)], x: i64, y: i64, w: i64, h: i64, lang: &str, heading: Option<&str>, accent: &str) -> String {
    let mut paras = String::new();
    let plain: Vec<(String, u8)> = items.iter().map(|(t, l, _)| (t.clone(), *l)).collect();
    let mut all = plain.clone();
    if let Some(hd) = heading {
        all.insert(0, (hd.to_string(), 0));
    }
    let size = fit_size(&all, w, h);
    if let Some(hd) = heading {
        let _ = write!(
            paras,
            "<a:p><a:pPr marL=\"0\" indent=\"0\"><a:spcBef><a:spcPts val=\"0\"/></a:spcBef><a:buNone/></a:pPr>{}</a:p>",
            run(hd, size + 200, true, accent, lang)
        );
    }
    for (t, lvl, bold) in items {
        let lvl = (*lvl).min(4) as i64;
        let sz = (size - lvl * 200).max(1000);
        let marl = 342_900 + lvl * 342_900;
        let ch = if lvl % 2 == 0 { "•" } else { "–" };
        let _ = write!(
            paras,
            "<a:p><a:pPr marL=\"{marl}\" indent=\"-285750\" lvl=\"{lvl}\"><a:spcBef><a:spcPts val=\"{}\"/></a:spcBef><a:buFont typeface=\"Arial\"/><a:buChar char=\"{ch}\"/></a:pPr>{}</a:p>",
            if lvl == 0 { 800 } else { 300 },
            run(t, sz, *bold, "262626", lang)
        );
    }
    if paras.is_empty() {
        paras.push_str("<a:p><a:endParaRPr lang=\"en-US\"/></a:p>");
    }
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph {ph}/></p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>{paras}</p:txBody></p:sp>",
        ids.id(),
        xfrm(x, y, w, h)
    )
}

#[allow(clippy::too_many_arguments)] // flat shape geometry and text parameters, mirrors the OOXML attributes
fn textbox(ids: &mut Ids, text: &str, x: i64, y: i64, w: i64, h: i64, size: i64, italic: bool, color: &str, algn: &str, lang: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"TextBox\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap=\"square\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn=\"{algn}\"/>{}</a:p></p:txBody></p:sp>",
        ids.id(),
        xfrm(x, y, w, h),
        runs_with_breaks(
            text,
            &format!(
                "<a:rPr lang=\"{lang}\" sz=\"{size}\" i=\"{}\" dirty=\"0\"><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill></a:rPr>",
                italic as u8
            )
        )
    )
}

fn rect(ids: &mut Ids, x: i64, y: i64, w: i64, h: i64, color: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"Accent\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>",
        ids.id(),
        xfrm(x, y, w, h)
    )
}

/// Register an image, returning (rId, media file name, image).
fn add_image(
    src: &ImageSource,
    opts: &RenderOptions,
    media: &mut Vec<(String, Vec<u8>, ImgFormat)>,
    rels: &mut Vec<(String, &'static str, String)>,
) -> Result<(String, LoadedImage)> {
    let li = load_image(src, opts)?;
    let n = media.len() + 1;
    let name = format!("image{n}.{}", li.format.ext());
    media.push((name.clone(), li.bytes.clone(), li.format));
    let rid = format!("rId{}", rels.len() + 2);
    rels.push((rid.clone(), "image", format!("../media/{name}")));
    Ok((rid, li))
}

#[allow(clippy::too_many_arguments)]
fn pic_shape(ids: &mut Ids, rid: &str, li: &LoadedImage, bx: i64, by: i64, bw: i64, bh: i64, alt: &str) -> String {
    // fit inside the box, centered
    let ar = li.width as f64 / li.height as f64;
    let (mut w, mut h) = (bw as f64, bw as f64 / ar);
    if h > bh as f64 {
        h = bh as f64;
        w = h * ar;
    }
    let x = bx + ((bw as f64 - w) / 2.0) as i64;
    let y = by + ((bh as f64 - h) / 2.0) as i64;
    format!(
        "<p:pic><p:nvPicPr><p:cNvPr id=\"{}\" name=\"Picture\" descr=\"{}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
        ids.id(),
        xml_escape(alt),
        xfrm(x, y, w as i64, h as i64)
    )
}

fn bullets_of(b: &[Bullet]) -> Vec<(String, u8, bool)> {
    b.iter()
        .map(|b| {
            let (t, l, bold) = b.parts();
            (t.to_string(), l, bold)
        })
        .collect()
}

fn build_slide(
    s: &SlideSpec,
    accent: &str,
    lang: &str,
    opts: &RenderOptions,
    media: &mut Vec<(String, Vec<u8>, ImgFormat)>,
) -> Result<SlideOut> {
    let mut ids = Ids { next: 1 };
    let mut rels: Vec<(String, &'static str, String)> = Vec::new();
    let mut shapes = String::new();
    let mut bg = String::new();
    let layout;
    let notes;
    const TITLE_Y: i64 = 380_000;
    const TITLE_H: i64 = 900_000;
    const BODY_Y: i64 = 1_600_200;
    const BODY_H: i64 = 4_525_000;

    match s {
        SlideSpec::Title { title, subtitle, notes: n } => {
            layout = 1;
            notes = n.clone();
            bg = format!("<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{accent}\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>");
            shapes.push_str(&title_shape(&mut ids, title, "FFFFFF", lang, "type=\"ctrTitle\"", MX, 2_000_000, CW, 1_500_000, 4400, "b", "l"));
            let sub = subtitle.clone().unwrap_or_default();
            shapes.push_str(&format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"Subtitle\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"subTitle\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr marL=\"0\" indent=\"0\" algn=\"l\"><a:buNone/></a:pPr>{}</a:p></p:txBody></p:sp>",
                ids.id(),
                xfrm(MX, 3_700_000, CW, 1_200_000),
                if sub.is_empty() { "<a:endParaRPr lang=\"en-US\"/>".to_string() } else { run(&sub, 2400, false, "DCE6F2", lang) }
            ));
        }
        SlideSpec::Section { title, subtitle, notes: n } => {
            layout = 5;
            notes = n.clone();
            bg = format!("<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{accent}\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>");
            shapes.push_str(&title_shape(&mut ids, title, "FFFFFF", lang, "type=\"title\"", MX, 2_300_000, CW, 1_300_000, 4000, "b", "l"));
            let sub = subtitle.clone().unwrap_or_default();
            shapes.push_str(&format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"Text\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr marL=\"0\" indent=\"0\"><a:buNone/></a:pPr>{}</a:p></p:txBody></p:sp>",
                ids.id(),
                xfrm(MX, 3_700_000, CW, 1_000_000),
                if sub.is_empty() { "<a:endParaRPr lang=\"en-US\"/>".to_string() } else { run(&sub, 2200, false, "DCE6F2", lang) }
            ));
        }
        SlideSpec::Content { title, bullets, image, notes: n } => {
            layout = 2;
            notes = n.clone();
            shapes.push_str(&rect(&mut ids, 0, 0, 160_000, H, accent));
            shapes.push_str(&title_shape(&mut ids, title, accent, lang, "type=\"title\"", MX, TITLE_Y, CW, TITLE_H, 3200, "ctr", "l"));
            let items = bullets_of(bullets);
            match image {
                Some(img) => {
                    let (rid, li) = add_image(img, opts, media, &mut rels)?;
                    let tw = 6_400_000;
                    shapes.push_str(&body_shape(&mut ids, "Content", "idx=\"1\"", &items, MX, BODY_Y, tw, BODY_H, lang, None, accent));
                    shapes.push_str(&pic_shape(&mut ids, &rid, &li, MX + tw + 300_000, BODY_Y, CW - tw - 300_000, BODY_H, title));
                }
                None => shapes.push_str(&body_shape(&mut ids, "Content", "idx=\"1\"", &items, MX, BODY_Y, CW, BODY_H, lang, None, accent)),
            }
        }
        SlideSpec::TwoColumn { title, left, right, notes: n } => {
            layout = 3;
            notes = n.clone();
            shapes.push_str(&rect(&mut ids, 0, 0, 160_000, H, accent));
            shapes.push_str(&title_shape(&mut ids, title, accent, lang, "type=\"title\"", MX, TITLE_Y, CW, TITLE_H, 3200, "ctr", "l"));
            let colw = 5_334_000;
            for (i, (col, x)) in [(left, MX), (right, 6_248_400i64)].into_iter().enumerate() {
                let Column { heading, bullets, image } = col;
                let items = bullets_of(bullets);
                let (mut text_h, mut img_box) = (BODY_H, None);
                if let Some(img) = image {
                    let (rid, li) = add_image(img, opts, media, &mut rels)?;
                    if items.is_empty() && heading.is_none() {
                        img_box = Some((rid, li, BODY_Y, BODY_H));
                        text_h = 0;
                    } else {
                        text_h = 2_400_000;
                        img_box = Some((rid, li, BODY_Y + text_h + 100_000, BODY_H - text_h - 100_000));
                    }
                }
                if text_h > 0 {
                    shapes.push_str(&body_shape(&mut ids, if i == 0 { "Left" } else { "Right" }, &format!("sz=\"half\" idx=\"{}\"", i + 1), &items, x, BODY_Y, colw, text_h, lang, heading.as_deref(), accent));
                }
                if let Some((rid, li, y, h)) = img_box {
                    shapes.push_str(&pic_shape(&mut ids, &rid, &li, x, y, colw, h, title));
                }
            }
        }
        SlideSpec::Image { title, image, caption, notes: n } => {
            layout = 4;
            notes = n.clone();
            let mut top = 380_000;
            if let Some(t) = title {
                shapes.push_str(&rect(&mut ids, 0, 0, 160_000, H, accent));
                shapes.push_str(&title_shape(&mut ids, t, accent, lang, "type=\"title\"", MX, TITLE_Y, CW, TITLE_H, 3200, "ctr", "l"));
                top = BODY_Y;
            } else {
                // layout "titleOnly" requires a title placeholder; keep an empty one off-slide-content
                shapes.push_str(&format!(
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"{}\" name=\"Title\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>",
                    ids.id(),
                    xfrm(MX, 100_000, CW, 200_000)
                ));
            }
            let cap_h = if caption.is_some() { 450_000 } else { 0 };
            let (rid, li) = add_image(image, opts, media, &mut rels)?;
            let avail_h = H - top - 350_000 - cap_h;
            shapes.push_str(&pic_shape(&mut ids, &rid, &li, MX, top, CW, avail_h, caption.as_deref().or(title.as_deref()).unwrap_or("image")));
            if let Some(c) = caption {
                shapes.push_str(&textbox(&mut ids, c, MX, H - 350_000 - cap_h, CW, cap_h, 1400, true, "595959", "ctr", lang));
            }
        }
        SlideSpec::Table { title, header, rows, notes: n } => {
            layout = 4;
            notes = n.clone();
            shapes.push_str(&rect(&mut ids, 0, 0, 160_000, H, accent));
            shapes.push_str(&title_shape(&mut ids, title, accent, lang, "type=\"title\"", MX, TITLE_Y, CW, TITLE_H, 3200, "ctr", "l"));
            let ncols = header.len().max(rows.iter().map(|r| r.len()).max().unwrap_or(0)).max(1);
            let nrows = rows.len() + 1;
            let row_h = ((BODY_H as f64) / nrows as f64).min(520_000.0) as i64;
            let size = if nrows > 12 { 1100 } else if nrows > 8 { 1300 } else { 1600 };
            let colw = CW / ncols as i64;
            let mut t = String::new();
            let _ = write!(t, "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{}\" name=\"Table\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{MX}\" y=\"{BODY_Y}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"1\" bandRow=\"1\"/><a:tblGrid>", ids.id(), colw * ncols as i64, row_h * nrows as i64);
            for _ in 0..ncols {
                let _ = write!(t, "<a:gridCol w=\"{colw}\"/>");
            }
            t.push_str("</a:tblGrid>");
            let border = |tag: &str| format!("<a:{tag} w=\"6350\"><a:solidFill><a:srgbClr val=\"BFBFBF\"/></a:solidFill></a:{tag}>");
            let borders = format!("{}{}{}{}", border("lnL"), border("lnR"), border("lnT"), border("lnB"));
            let cell = |text: &str, head: bool, band: bool| {
                let (color, fill) = if head {
                    ("FFFFFF", accent.to_string())
                } else if band {
                    ("262626", "F2F2F2".to_string())
                } else {
                    ("262626", "FFFFFF".to_string())
                };
                let body = if text.is_empty() { "<a:endParaRPr lang=\"en-US\"/>".to_string() } else { run(text, size, head, color, lang) };
                format!("<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>{body}</a:p></a:txBody><a:tcPr marL=\"91440\" marR=\"91440\" marT=\"45720\" marB=\"45720\" anchor=\"ctr\">{borders}<a:solidFill><a:srgbClr val=\"{fill}\"/></a:solidFill></a:tcPr></a:tc>")
            };
            let _ = write!(t, "<a:tr h=\"{row_h}\">");
            for c in 0..ncols {
                t.push_str(&cell(header.get(c).map(String::as_str).unwrap_or(""), true, false));
            }
            t.push_str("</a:tr>");
            for (ri, r) in rows.iter().enumerate() {
                let _ = write!(t, "<a:tr h=\"{row_h}\">");
                for c in 0..ncols {
                    t.push_str(&cell(r.get(c).map(String::as_str).unwrap_or(""), false, ri % 2 == 1));
                }
                t.push_str("</a:tr>");
            }
            t.push_str("</a:tbl></a:graphicData></a:graphic></p:graphicFrame>");
            shapes.push_str(&t);
        }
    }

    // rIds: layout is rId1; images start at rId2 (see add_image)
    let mut all_rels = vec![("rId1".to_string(), "slideLayout", format!("../slideLayouts/slideLayout{layout}.xml"))];
    all_rels.extend(rels);
    let xml = format!(
        "{XML_DECL}<p:sld {NS}><p:cSld>{bg}<p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    );
    Ok(SlideOut { xml, rels: all_rels, notes: notes.filter(|n| !n.trim().is_empty()) })
}

fn notes_slide_xml(text: &str, lang: &str) -> String {
    let paras: String = text
        .lines()
        .map(|l| format!("<a:p><a:r><a:rPr lang=\"{lang}\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>", xml_escape(l)))
        .collect();
    let paras = if paras.is_empty() { "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>".to_string() } else { paras };
    format!(
        "{XML_DECL}<p:notes {NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>\
<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>\
<p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{paras}</p:txBody></p:sp>\
</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"
    )
}

fn notes_master_xml() -> String {
    format!(
        "{XML_DECL}<p:notesMaster {NS}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>\
<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\" idx=\"2\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"1143000\"/><a:ext cx=\"5486400\" cy=\"3086100\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/><a:ln w=\"12700\"><a:solidFill><a:prstClr val=\"black\"/></a:solidFill></a:ln></p:spPr></p:sp>\
<p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" sz=\"quarter\" idx=\"3\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"4400550\"/><a:ext cx=\"5486400\" cy=\"3600450\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr vert=\"horz\" lIns=\"91440\" tIns=\"45720\" rIns=\"91440\" bIns=\"45720\" rtlCol=\"0\"/><a:lstStyle/><a:p><a:pPr lvl=\"0\"/><a:r><a:rPr lang=\"en-US\"/><a:t>Notes</a:t></a:r></a:p></p:txBody></p:sp>\
</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:notesStyle><a:lvl1pPr marL=\"0\" algn=\"l\" defTabSz=\"914400\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\"><a:defRPr sz=\"1200\" kern=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:ea typeface=\"+mn-ea\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:lvl1pPr></p:notesStyle></p:notesMaster>"
    )
}

fn master_xml(accent: &str, lang: &str) -> String {
    let ph = |id: u32, name: &str, ph: &str, x: i64, y: i64, w: i64, h: i64, anchor: &str| {
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph {ph}/></p:nvPr></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr vert=\"horz\" lIns=\"91440\" tIns=\"45720\" rIns=\"91440\" bIns=\"45720\" rtlCol=\"0\" anchor=\"{anchor}\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr lvl=\"0\"/><a:r><a:rPr lang=\"{lang}\"/><a:t>Click to edit</a:t></a:r></a:p></p:txBody></p:sp>",
            xfrm(x, y, w, h)
        )
    };
    let title = ph(2, "Title Placeholder 1", "type=\"title\"", MX, 380_000, CW, 900_000, "ctr");
    let body = ph(3, "Text Placeholder 2", "type=\"body\" idx=\"1\"", MX, 1_600_200, CW, 4_525_000, "t");
    let lvl = |n: u8, marl: i64, sz: i64| {
        format!(
            "<a:lvl{n}pPr marL=\"{marl}\" indent=\"-285750\" algn=\"l\" defTabSz=\"914400\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\"><a:spcBef><a:spcPct val=\"20000\"/></a:spcBef><a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/><a:defRPr sz=\"{sz}\" kern=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:ea typeface=\"+mn-ea\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:lvl{n}pPr>"
        )
    };
    format!(
        "{XML_DECL}<p:sldMaster {NS}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>{title}{body}</p:spTree></p:cSld>\
<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
<p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/><p:sldLayoutId id=\"2147483650\" r:id=\"rId2\"/><p:sldLayoutId id=\"2147483651\" r:id=\"rId3\"/><p:sldLayoutId id=\"2147483652\" r:id=\"rId4\"/><p:sldLayoutId id=\"2147483653\" r:id=\"rId5\"/></p:sldLayoutIdLst>\
<p:txStyles><p:titleStyle><a:lvl1pPr algn=\"l\" defTabSz=\"914400\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\"><a:spcBef><a:spcPct val=\"0\"/></a:spcBef><a:buNone/><a:defRPr sz=\"3200\" b=\"1\" kern=\"1200\"><a:solidFill><a:srgbClr val=\"{accent}\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/><a:ea typeface=\"+mj-ea\"/><a:cs typeface=\"+mj-cs\"/></a:defRPr></a:lvl1pPr></p:titleStyle>\
<p:bodyStyle>{}{}{}{}{}</p:bodyStyle><p:otherStyle><a:defPPr><a:defRPr lang=\"en-US\"/></a:defPPr></p:otherStyle></p:txStyles></p:sldMaster>",
        lvl(1, 342_900, 2800),
        lvl(2, 685_800, 2400),
        lvl(3, 1_028_700, 2000),
        lvl(4, 1_371_600, 1800),
        lvl(5, 1_714_500, 1800),
    )
}

fn theme_xml(accent: &str) -> String {
    format!(
        "{XML_DECL}<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Polymind\"><a:themeElements>\
<a:clrScheme name=\"Polymind\"><a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1><a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"1F2937\"/></a:dk2><a:lt2><a:srgbClr val=\"F3F4F6\"/></a:lt2>\
<a:accent1><a:srgbClr val=\"{accent}\"/></a:accent1><a:accent2><a:srgbClr val=\"ED7D31\"/></a:accent2><a:accent3><a:srgbClr val=\"70AD47\"/></a:accent3><a:accent4><a:srgbClr val=\"FFC000\"/></a:accent4><a:accent5><a:srgbClr val=\"5B9BD5\"/></a:accent5><a:accent6><a:srgbClr val=\"7F7F7F\"/></a:accent6>\
<a:hlink><a:srgbClr val=\"0563C1\"/></a:hlink><a:folHlink><a:srgbClr val=\"954F72\"/></a:folHlink></a:clrScheme>\
<a:fontScheme name=\"Polymind\"><a:majorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont><a:minorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>\
<a:fmtScheme name=\"Office\"><a:fillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:fillStyleLst>\
<a:lnStyleLst><a:ln w=\"6350\" cap=\"flat\" cmpd=\"sng\" algn=\"ctr\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:prstDash val=\"solid\"/></a:ln><a:ln w=\"12700\" cap=\"flat\" cmpd=\"sng\" algn=\"ctr\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:prstDash val=\"solid\"/></a:ln><a:ln w=\"19050\" cap=\"flat\" cmpd=\"sng\" algn=\"ctr\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:prstDash val=\"solid\"/></a:ln></a:lnStyleLst>\
<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>\
<a:bgFillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme>\
</a:themeElements></a:theme>"
    )
}
