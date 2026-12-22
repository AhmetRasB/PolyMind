//! DOCX renderer (docx-rs).

use docx_rs::*;

use crate::spec::{Align, Block, DocumentSpec, Inlines, Run as SRun};
use crate::util::{core_props_xml, is_safe_url, load_image, valid_hex_color, zip_replace};
use crate::{ArtifactError, RenderOptions, Rendered, Result};

const PAGE_W: u32 = 11906; // A4 twips
const PAGE_H: u32 = 16838;
const MARGIN: i32 = 1440;

pub fn render_docx(spec: &DocumentSpec, opts: &RenderOptions) -> Result<Rendered> {
    let spec = crate::markdown::resolve(spec, opts)?;
    let (pw, ph) = if spec.landscape { (PAGE_H, PAGE_W) } else { (PAGE_W, PAGE_H) };
    let content_w = (pw as i32 - 2 * MARGIN) as usize;

    let mut docx = Docx::new()
        .page_size(pw, ph)
        .page_margin(PageMargin::new().top(MARGIN).bottom(MARGIN).left(MARGIN).right(MARGIN))
        .default_fonts(
            RunFonts::new().ascii("Calibri").hi_ansi("Calibri").east_asia("Calibri").cs("Calibri"),
        )
        .default_size(22);
    if spec.landscape {
        docx = docx.page_orient(PageOrientationType::Landscape);
    }
    docx = docx.default_line_spacing(LineSpacing::new().after(120).line(276));

    // Styles.
    let sizes = [40usize, 32, 28, 26, 24, 22];
    docx = docx.add_style(
        Style::new("Title", StyleType::Paragraph).name("Title").size(52).bold().color("1F3864"),
    );
    for (i, sz) in sizes.iter().enumerate() {
        let id = format!("Heading{}", i + 1);
        docx = docx.add_style(
            Style::new(&id, StyleType::Paragraph)
                .name(format!("heading {}", i + 1))
                .based_on("Normal")
                .next("Normal")
                .size(*sz)
                .bold()
                .color("1F3864")
                .outline_lvl(i),
        );
    }

    // Numbering definitions: abstract 1 = bullets, abstract 2 = decimal.
    docx = docx.add_abstract_numbering(abstract_numbering(1, true));
    docx = docx.add_abstract_numbering(abstract_numbering(2, false));
    docx = docx.add_numbering(Numbering::new(1, 1));
    let mut next_num_id = 2usize;

    if let Some(h) = spec.header.as_deref().filter(|s| !s.is_empty()) {
        docx = docx.header(Header::new().add_paragraph(field_paragraph(h, Some(AlignmentType::Right), 18, "595959")));
    }
    if let Some(f) = spec.footer.as_deref().filter(|s| !s.is_empty()) {
        docx = docx.footer(Footer::new().add_paragraph(field_paragraph(f, Some(AlignmentType::Center), 18, "595959")));
    }

    let mut n_tables = 0;
    let mut n_images = 0;
    let mut n_words = 0usize;

    if spec.show_title && !spec.title.trim().is_empty() {
        docx = docx.add_paragraph(Paragraph::new().style("Title").add_run(Run::new().add_text(&spec.title)));
    }

    for block in &spec.blocks {
        match block {
            Block::Heading { level, text } => {
                let lvl = (*level).clamp(1, 6);
                n_words += words(text);
                let mut p = Paragraph::new().style(&format!("Heading{lvl}")).keep_next(true);
                p = add_inlines(p, text, false);
                docx = docx.add_paragraph(p);
            }
            Block::Paragraph { text, align } => {
                n_words += words(text);
                let mut p = Paragraph::new().align(map_align(*align));
                p = add_inlines(p, text, false);
                docx = docx.add_paragraph(p);
            }
            Block::List { ordered, items } => {
                let nid = if *ordered {
                    let id = next_num_id;
                    next_num_id += 1;
                    // Word continues the count across every list that shares an abstract
                    // numbering unless the level starts over explicitly.
                    docx = docx.add_numbering(
                        (0..9).fold(Numbering::new(id, 2), |n, l| n.add_override(LevelOverride::new(l).start(1))),
                    );
                    id
                } else {
                    1
                };
                for it in items {
                    let (text, level) = it.parts();
                    n_words += words(&text);
                    let mut p = Paragraph::new().numbering(NumberingId::new(nid), IndentLevel::new(level as usize));
                    p = add_inlines(p, &text, false);
                    docx = docx.add_paragraph(p);
                }
            }
            Block::Table(t) => {
                n_tables += 1;
                let ncols = t.header.len().max(t.rows.iter().map(|r| r.len()).max().unwrap_or(0));
                if ncols == 0 {
                    continue;
                }
                let widths = column_widths(t, ncols, content_w);
                let mut rows = Vec::new();
                if !t.header.is_empty() {
                    let mut cells = Vec::new();
                    for (c, &w) in widths.iter().enumerate().take(ncols) {
                        let txt = t.header.get(c).cloned().unwrap_or_default();
                        n_words += words(&txt);
                        let p = add_inlines(Paragraph::new(), &txt, true);
                        cells.push(
                            TableCell::new()
                                .add_paragraph(p)
                                .width(w, WidthType::Dxa)
                                .shading(Shading::new().shd_type(ShdType::Clear).fill("D9E2F3")),
                        );
                    }
                    rows.push(TableRow::new(cells).cant_split());
                }
                for r in &t.rows {
                    let mut cells = Vec::new();
                    for (c, &w) in widths.iter().enumerate().take(ncols) {
                        let txt = r.get(c).cloned().unwrap_or_default();
                        n_words += words(&txt);
                        let p = add_inlines(Paragraph::new(), &txt, false);
                        cells.push(TableCell::new().add_paragraph(p).width(w, WidthType::Dxa));
                    }
                    rows.push(TableRow::new(cells).cant_split());
                }
                let mut table = Table::new(rows).set_grid(widths.clone()).width(content_w, WidthType::Dxa);
                table = table.set_borders(
                    TableBorders::new()
                        .set(TableBorder::new(TableBorderPosition::Top).size(4).color("8EA9DB"))
                        .set(TableBorder::new(TableBorderPosition::Bottom).size(4).color("8EA9DB"))
                        .set(TableBorder::new(TableBorderPosition::Left).size(4).color("8EA9DB"))
                        .set(TableBorder::new(TableBorderPosition::Right).size(4).color("8EA9DB"))
                        .set(TableBorder::new(TableBorderPosition::InsideH).size(4).color("B4C6E7"))
                        .set(TableBorder::new(TableBorderPosition::InsideV).size(4).color("B4C6E7")),
                );
                table = table.margins(TableCellMargins::new().margin(60, 100, 60, 100));
                docx = docx.add_table(table);
                // A paragraph after a table keeps Word from gluing the next table to this one.
                let mut after = Paragraph::new();
                if let Some(cap) = &t.caption {
                    after = after.align(AlignmentType::Center).add_run(Run::new().add_text(cap).italic().size(18));
                }
                docx = docx.add_paragraph(after);
            }
            Block::Image(img) => {
                let li = load_image(&img.source, opts)?;
                n_images += 1;
                // `width_px: 0` means "natural size", not an invisible zero-size picture.
                let mut w_px = img.width_px.filter(|w| *w > 0).unwrap_or(li.width) as f64;
                let max_px = content_w as f64 / 15.0; // twips -> px @96dpi
                if w_px > max_px {
                    w_px = max_px;
                }
                let h_px = w_px * li.height as f64 / li.width as f64;
                let pic = Pic::new_with_dimensions(li.bytes.clone(), li.width, li.height)
                    .size((w_px * 9525.0) as u32, (h_px * 9525.0) as u32);
                docx = docx.add_paragraph(
                    Paragraph::new().align(AlignmentType::Center).keep_next(img.caption.is_some()).add_run(Run::new().add_image(pic)),
                );
                if let Some(c) = &img.caption {
                    docx = docx.add_paragraph(
                        Paragraph::new().align(AlignmentType::Center).add_run(Run::new().add_text(c).italic().size(18)),
                    );
                }
            }
            Block::Code { text } => {
                for line in text.split('\n') {
                    let line = line.trim_end_matches('\r');
                    let mut r = Run::new().fonts(RunFonts::new().ascii("Consolas").hi_ansi("Consolas")).size(19);
                    r = if line.is_empty() { r.add_text(" ") } else { r.add_text(line) };
                    docx = docx.add_paragraph(
                        Paragraph::new()
                            .line_spacing(LineSpacing::new().after(0).line(240))
                            .indent(Some(120), None, None, None)
                            .add_run(r.shading(Shading::new().shd_type(ShdType::Clear).fill("F2F2F2"))),
                    );
                }
                docx = docx.add_paragraph(Paragraph::new());
            }
            Block::PageBreak => {
                docx = docx.add_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)));
            }
        }
    }

    let mut buf = std::io::Cursor::new(Vec::new());
    docx.build().pack(&mut buf).map_err(|e| ArtifactError::Render(format!("docx: {e}")))?;
    let lang = spec.language.clone().unwrap_or_else(|| "en-US".into());
    let bytes = zip_replace(
        &buf.into_inner(),
        "docProps/core.xml",
        core_props_xml(&spec.title, spec.author.as_deref().unwrap_or("Polymind"), &lang).as_bytes(),
    )?;
    Ok(Rendered {
        bytes,
        ext: "docx",
        summary: format!(
            "Word document, {} blocks, {} words, {} tables, {} images",
            spec.blocks.len(),
            n_words,
            n_tables,
            n_images
        ),
    })
}

fn words(i: &Inlines) -> usize {
    i.plain().split_whitespace().count()
}

fn map_align(a: Align) -> AlignmentType {
    match a {
        Align::Left => AlignmentType::Left,
        Align::Center => AlignmentType::Center,
        Align::Right => AlignmentType::Right,
        Align::Justify => AlignmentType::Both,
    }
}

fn abstract_numbering(id: usize, bullet: bool) -> AbstractNumbering {
    let mut a = AbstractNumbering::new(id);
    let bullets = ["•", "◦", "▪"];
    for lvl in 0..9usize {
        let left = 720 + (lvl as i32) * 360;
        let (fmt, text) = if bullet {
            ("bullet", bullets[lvl % 3].to_string())
        } else {
            (
                match lvl % 3 {
                    0 => "decimal",
                    1 => "lowerLetter",
                    _ => "lowerRoman",
                },
                format!("%{}.", lvl + 1),
            )
        };
        let mut level = Level::new(lvl, Start::new(1), NumberFormat::new(fmt), LevelText::new(text), LevelJc::new("left"))
            .indent(Some(left), Some(SpecialIndentType::Hanging(360)), None, None);
        if bullet {
            level = level.fonts(RunFonts::new().ascii("Arial").hi_ansi("Arial"));
        }
        a = a.add_level(level);
    }
    a
}

fn add_inlines(mut p: Paragraph, text: &Inlines, force_bold: bool) -> Paragraph {
    for r in text.runs() {
        if r.text.is_empty() {
            continue;
        }
        match r.link.as_deref().filter(|u| is_safe_url(u)) {
            Some(url) => {
                let mut run = style_run(Run::new(), &r, force_bold);
                run = run.add_text(&r.text).color("0563C1").underline("single");
                p = p.add_hyperlink(Hyperlink::new(url, HyperlinkType::External).add_run(run));
            }
            None => {
                let mut run = style_run(Run::new(), &r, force_bold);
                for (i, part) in r.text.split('\n').enumerate() {
                    if i > 0 {
                        run = run.add_break(BreakType::TextWrapping);
                    }
                    run = run.add_text(part);
                }
                p = p.add_run(run);
            }
        }
    }
    p
}

fn style_run(mut run: Run, r: &SRun, force_bold: bool) -> Run {
    if r.bold || force_bold {
        run = run.bold();
    }
    if r.italic {
        run = run.italic();
    }
    if r.underline {
        run = run.underline("single");
    }
    if r.code {
        run = run
            .fonts(RunFonts::new().ascii("Consolas").hi_ansi("Consolas"))
            .shading(Shading::new().shd_type(ShdType::Clear).fill("F2F2F2"));
    }
    if let Some(c) = r.color.as_deref().and_then(valid_hex_color) {
        run = run.color(c);
    }
    run
}

/// Header / footer paragraph; `{page}` / `{pages}` become live fields.
fn field_paragraph(text: &str, align: Option<AlignmentType>, size: usize, color: &str) -> Paragraph {
    let mut p = Paragraph::new();
    if let Some(a) = align {
        p = p.align(a);
    }
    let mut rest = text;
    loop {
        let next = [("{page}", true), ("{pages}", false)]
            .iter()
            .filter_map(|(tok, is_page)| rest.find(tok).map(|i| (i, *tok, *is_page)))
            .min_by_key(|(i, _, _)| *i);
        match next {
            Some((i, tok, is_page)) => {
                if i > 0 {
                    p = p.add_run(Run::new().add_text(&rest[..i]).size(size).color(color));
                }
                p = if is_page { p.add_page_num(PageNum::new()) } else { p.add_num_pages(NumPages::new()) };
                rest = &rest[i + tok.len()..];
            }
            None => {
                if !rest.is_empty() {
                    p = p.add_run(Run::new().add_text(rest).size(size).color(color));
                }
                break;
            }
        }
    }
    p
}

/// Column widths in twips summing to `total`.
pub(crate) fn column_widths(t: &crate::spec::TableBlock, ncols: usize, total: usize) -> Vec<usize> {
    let mut weights: Vec<f64> = if t.column_widths.len() == ncols && t.column_widths.iter().all(|w| *w > 0.0) {
        t.column_widths.clone()
    } else {
        // auto: based on longest content per column, clamped.
        (0..ncols)
            .map(|c| {
                let mut m = t.header.get(c).map(|h| h.plain().chars().count()).unwrap_or(0);
                for r in &t.rows {
                    if let Some(cell) = r.get(c) {
                        m = m.max(cell.plain().chars().count().min(60));
                    }
                }
                (m.clamp(4, 40)) as f64
            })
            .collect()
    };
    let sum: f64 = weights.iter().sum();
    if sum <= 0.0 {
        weights = vec![1.0; ncols];
    }
    let sum: f64 = weights.iter().sum();
    let mut out: Vec<usize> = weights.iter().map(|w| ((w / sum) * total as f64) as usize).collect();
    let diff = total.saturating_sub(out.iter().sum::<usize>());
    if let Some(l) = out.last_mut() {
        *l += diff;
    }
    out
}
