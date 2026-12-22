//! PDF renderer: own layout engine + minimal PDF writer. Embeds subsetted DejaVu Sans
//! (regular / bold / oblique / bold-oblique; free license, see `assets/fonts/DEJAVU-LICENSE.txt`)
//! as Type0 / Identity-H fonts with a ToUnicode map, so every glyph the font has (Turkish
//! ğüşıöçİ included) renders and the text stays extractable / searchable.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;

use flate2::write::ZlibEncoder;
use flate2::Compression;

use crate::spec::{Align, Block, DocumentSpec, Inlines, ListItem, TableBlock};
use crate::util::{is_safe_url, load_image, valid_hex_color, ImgFormat, LoadedImage};
use crate::{ArtifactError, RenderOptions, Rendered, Result};

static FONT_FILES: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/DejaVuSans.ttf"),
    include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf"),
    include_bytes!("../assets/fonts/DejaVuSans-Oblique.ttf"),
    include_bytes!("../assets/fonts/DejaVuSans-BoldOblique.ttf"),
];

type Rgb = (f32, f32, f32);
const BLACK: Rgb = (0.1, 0.1, 0.1);
const HEAD: Rgb = (0.12, 0.22, 0.39);
const BLUE: Rgb = (0.02, 0.39, 0.76);
const GRAY: Rgb = (0.35, 0.35, 0.35);

fn style_idx(bold: bool, italic: bool) -> usize {
    (bold as usize) | ((italic as usize) << 1)
}

// ------------------------------------------------------------------- fonts

struct Face {
    face: ttf_parser::Face<'static>,
    upem: f64,
    /// original gid -> char (first seen)
    used: BTreeMap<u16, char>,
}

struct Fonts {
    faces: Vec<Face>,
}

impl Fonts {
    fn load() -> Result<Self> {
        let mut faces = Vec::new();
        for data in FONT_FILES.iter() {
            let face = ttf_parser::Face::parse(data, 0).map_err(|e| ArtifactError::Render(format!("font: {e}")))?;
            let upem = face.units_per_em() as f64;
            faces.push(Face { face, upem, used: BTreeMap::new() });
        }
        Ok(Self { faces })
    }

    fn gid(&self, style: usize, ch: char) -> u16 {
        let f = &self.faces[style].face;
        let ch = match ch {
            '\u{00A0}' | '\u{2007}' | '\u{202F}' => ' ',
            '\u{2011}' => '-',
            '\t' => ' ',
            c => c,
        };
        f.glyph_index(ch).or_else(|| f.glyph_index('?')).map(|g| g.0).unwrap_or(0)
    }

    fn advance(&self, style: usize, gid: u16) -> f64 {
        let f = &self.faces[style];
        f.face.glyph_hor_advance(ttf_parser::GlyphId(gid)).unwrap_or(0) as f64 / f.upem
    }

    fn width(&self, style: usize, text: &str, size: f64) -> f64 {
        text.chars().filter(|c| !is_skippable(*c)).map(|c| self.advance(style, self.gid(style, c))).sum::<f64>() * size
    }

    fn encode(&mut self, style: usize, text: &str) -> Vec<u16> {
        let mut out = Vec::new();
        for c in text.chars() {
            if is_skippable(c) {
                continue;
            }
            let g = self.gid(style, c);
            // ToUnicode: a glyph maps back to the first char drawn with it. Chars the font lacks
            // fall back to the `?` glyph, which must extract as `?`, not as that missing char.
            let shown = match c {
                '\t' | '\u{00A0}' | '\u{2007}' | '\u{202F}' => ' ',
                '\u{2011}' => '-',
                c if self.faces[style].face.glyph_index(c).is_none() => '?',
                c => c,
            };
            self.faces[style].used.entry(g).or_insert(shown);
            out.push(g);
        }
        out
    }
}

fn is_skippable(c: char) -> bool {
    (c.is_control() && c != '\t') || matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' | '\u{00AD}')
}

// ------------------------------------------------------------ page content

enum Op {
    Text { style: usize, size: f64, x: f64, y: f64, color: Rgb, gids: Vec<u16> },
    Raw(String),
}

struct Annot {
    rect: [f64; 4],
    url: String,
}

#[derive(Default)]
struct Page {
    ops: Vec<Op>,
    annots: Vec<Annot>,
    images: Vec<usize>,
}

#[derive(Clone)]
struct Piece {
    text: String,
    style: usize,
    w: f64,
    size: f64,
    color: Rgb,
    link: Option<String>,
    underline: bool,
    code: bool,
}

#[derive(Default)]
struct Line {
    pieces: Vec<Piece>,
    width: f64,
}

enum Tok {
    Word(Vec<Piece>, f64),
    Space(Piece),
    Newline,
}

#[derive(Clone, Default)]
struct RunStyle {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
    code: bool,
    link: Option<String>,
    color: Rgb,
}

struct Doc {
    fonts: Fonts,
    pages: Vec<Page>,
    cur: usize,
    images: Vec<LoadedImage>,
    w: f64,
    h: f64,
    ml: f64,
    mr: f64,
    mt: f64,
    mb: f64,
    y: f64,
}

impl Doc {
    fn new(landscape: bool) -> Result<Self> {
        let (w, h) = if landscape { (841.89, 595.28) } else { (595.28, 841.89) };
        Ok(Self {
            fonts: Fonts::load()?,
            pages: vec![Page::default()],
            cur: 0,
            images: Vec::new(),
            w,
            h,
            ml: 56.0,
            mr: 56.0,
            mt: 64.0,
            mb: 64.0,
            y: h - 64.0,
        })
    }

    fn content_w(&self) -> f64 {
        self.w - self.ml - self.mr
    }

    fn page(&mut self) -> &mut Page {
        let i = self.cur;
        &mut self.pages[i]
    }

    fn at_page_top(&self) -> bool {
        self.y >= self.h - self.mt - 0.5
    }

    fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.cur = self.pages.len() - 1;
        self.y = self.h - self.mt;
    }

    /// Start a new page unless `need` points still fit (or we are already at the top of a page).
    fn ensure(&mut self, need: f64) -> bool {
        if self.y - need < self.mb && !self.at_page_top() {
            self.new_page();
            true
        } else {
            false
        }
    }

    fn raw(&mut self, s: String) {
        self.page().ops.push(Op::Raw(s));
    }

    fn rect_fill(&mut self, x: f64, y: f64, w: f64, h: f64, c: Rgb) {
        self.raw(format!("{:.3} {:.3} {:.3} rg {:.2} {:.2} {:.2} {:.2} re f\n", c.0, c.1, c.2, x, y, w, h));
    }

    fn line_stroke(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, wd: f64, c: Rgb) {
        self.raw(format!("{:.3} {:.3} {:.3} RG {:.2} w {:.2} {:.2} m {:.2} {:.2} l S\n", c.0, c.1, c.2, wd, x1, y1, x2, y2));
    }

    fn rect_stroke(&mut self, x: f64, y: f64, w: f64, h: f64, c: Rgb) {
        self.raw(format!("{:.3} {:.3} {:.3} RG 0.5 w {:.2} {:.2} {:.2} {:.2} re S\n", c.0, c.1, c.2, x, y, w, h));
    }

    // ---- inline layout --------------------------------------------------

    fn tokenize(&self, runs: &[RunStyle], size: f64) -> Vec<Tok> {
        let mut toks: Vec<Tok> = Vec::new();
        let mut word: Vec<Piece> = Vec::new();
        fn flush(word: &mut Vec<Piece>, toks: &mut Vec<Tok>) {
            if !word.is_empty() {
                let w = word.iter().map(|p| p.w).sum();
                toks.push(Tok::Word(std::mem::take(word), w));
            }
        }
        for r in runs {
            let style = style_idx(r.bold, r.italic);
            let mk = |text: String| {
                let w = self.fonts.width(style, &text, size);
                Piece {
                    text,
                    style,
                    w,
                    size,
                    color: r.color,
                    link: r.link.clone(),
                    underline: r.underline || r.link.is_some(),
                    code: r.code,
                }
            };
            let mut cur = String::new();
            for ch in r.text.chars() {
                if ch == '\n' {
                    if !cur.is_empty() {
                        word.push(mk(std::mem::take(&mut cur)));
                    }
                    flush(&mut word, &mut toks);
                    toks.push(Tok::Newline);
                } else if ch.is_whitespace() && ch != '\u{00A0}' {
                    if !cur.is_empty() {
                        word.push(mk(std::mem::take(&mut cur)));
                    }
                    flush(&mut word, &mut toks);
                    if !matches!(toks.last(), Some(Tok::Space(_))) {
                        toks.push(Tok::Space(mk(" ".into())));
                    }
                } else {
                    cur.push(ch);
                }
            }
            if !cur.is_empty() {
                word.push(mk(cur));
            }
        }
        flush(&mut word, &mut toks);
        toks
    }

    /// Break styled runs into lines no wider than `width`.
    fn wrap(&self, runs: &[RunStyle], size: f64, width: f64) -> Vec<Line> {
        let toks = self.tokenize(runs, size);
        let mut lines: Vec<Line> = Vec::new();
        let mut cur = Line::default();
        fn push_pieces(cur: &mut Line, ps: Vec<Piece>) {
            for p in ps {
                cur.width += p.w;
                cur.pieces.push(p);
            }
        }
        for t in toks {
            match t {
                Tok::Newline => {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                Tok::Space(p) => {
                    if !cur.pieces.is_empty() {
                        push_pieces(&mut cur, vec![p]);
                    }
                }
                Tok::Word(ps, w) => {
                    if cur.width + w <= width + 0.01 {
                        push_pieces(&mut cur, ps);
                        continue;
                    }
                    if !cur.pieces.is_empty() {
                        trim_trailing_space(&mut cur);
                        lines.push(std::mem::take(&mut cur));
                    }
                    if w <= width {
                        push_pieces(&mut cur, ps);
                    } else {
                        // hard-break an over-long word by characters
                        for p in ps {
                            for ch in p.text.chars() {
                                let cw = self.fonts.width(p.style, &ch.to_string(), p.size);
                                if cur.width + cw > width && !cur.pieces.is_empty() {
                                    lines.push(std::mem::take(&mut cur));
                                }
                                cur.width += cw;
                                match cur.pieces.last_mut() {
                                    Some(l) if same_style(l, &p) => {
                                        l.text.push(ch);
                                        l.w += cw;
                                    }
                                    _ => {
                                        let mut np = p.clone();
                                        np.text = ch.to_string();
                                        np.w = cw;
                                        cur.pieces.push(np);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        trim_trailing_space(&mut cur);
        if !cur.pieces.is_empty() || lines.is_empty() {
            lines.push(cur);
        }
        lines
    }

    /// Draw one laid-out line with its baseline at `y`.
    fn draw_line(&mut self, line: &Line, x0: f64, y: f64, width: f64, align: Align, last: bool) {
        let mut extra = 0.0;
        let mut x = x0;
        match align {
            Align::Left => {}
            Align::Center => x = x0 + (width - line.width).max(0.0) / 2.0,
            Align::Right => x = x0 + (width - line.width).max(0.0),
            Align::Justify => {
                let spaces = line.pieces.iter().map(|p| p.text.matches(' ').count()).sum::<usize>();
                if !last && spaces > 0 && line.width < width {
                    extra = (width - line.width) / spaces as f64;
                }
            }
        }
        // pending text run (merged across pieces sharing font / size / colour so that words and
        // the spaces between them stay one string: better extraction and smaller files)
        let mut run: Option<(usize, f64, Rgb, f64, String)> = None;
        fn flush_run(d: &mut Doc, run: &mut Option<(usize, f64, Rgb, f64, String)>, y: f64) {
            if let Some((style, size, color, x, text)) = run.take() {
                let gids = d.fonts.encode(style, &text);
                if !gids.is_empty() {
                    d.page().ops.push(Op::Text { style, size, x, y, color, gids });
                }
            }
        }
        for p in &line.pieces {
            let nspaces = p.text.matches(' ').count() as f64;
            let pw = p.w + nspaces * extra;
            let visible = !p.text.trim().is_empty();
            if p.code && visible {
                self.rect_fill(x - 1.0, y - p.size * 0.25, pw + 2.0, p.size * 1.2, (0.94, 0.94, 0.94));
            }
            if visible {
                if p.underline {
                    self.line_stroke(x, y - 1.5, x + pw, y - 1.5, 0.5, p.color);
                }
                if let Some(u) = &p.link {
                    if is_safe_url(u) {
                        self.page().annots.push(Annot { rect: [x, y - p.size * 0.25, x + pw, y + p.size * 0.95], url: u.clone() });
                    }
                }
            }
            if extra > 0.0 {
                // justified: place words individually so the spaces stretch
                flush_run(self, &mut run, y);
                let mut cx = x;
                for (i, part) in p.text.split(' ').enumerate() {
                    if i > 0 {
                        cx += self.fonts.width(p.style, " ", p.size) + extra;
                    }
                    if !part.is_empty() {
                        let gids = self.fonts.encode(p.style, part);
                        self.page().ops.push(Op::Text { style: p.style, size: p.size, x: cx, y, color: p.color, gids });
                        cx += self.fonts.width(p.style, part, p.size);
                    }
                }
            } else {
                match &mut run {
                    Some((st, sz, col, _, text)) if *st == p.style && *sz == p.size && *col == p.color => text.push_str(&p.text),
                    _ => {
                        flush_run(self, &mut run, y);
                        run = Some((p.style, p.size, p.color, x, p.text.clone()));
                    }
                }
            }
            x += pw;
        }
        flush_run(self, &mut run, y);
    }

    /// Flow a paragraph into the document at indentation `indent`.
    fn paragraph(&mut self, runs: &[RunStyle], size: f64, indent: f64, align: Align, space_after: f64, keep_next: f64) {
        let width = self.content_w() - indent;
        let lines = self.wrap(runs, size, width);
        let lh = size * 1.32;
        let n = lines.len();
        if keep_next > 0.0 {
            self.ensure(lh * n.min(2) as f64 + keep_next);
        }
        for (i, l) in lines.iter().enumerate() {
            let need = if n > 2 && (i == 0 || i == n - 2) { lh * 2.0 } else { lh };
            self.ensure(need);
            let y = self.y - size;
            let x0 = self.ml + indent;
            self.draw_line(l, x0, y, width, align, i + 1 == n);
            self.y -= lh;
        }
        self.y -= space_after;
    }

    fn list(&mut self, ordered: bool, items: &[ListItem]) {
        let size = 11.0;
        let lh = size * 1.32;
        let mut counters = [0usize; 6];
        for it in items {
            let (text, level) = it.parts();
            let level = (level as usize).min(5);
            for c in counters.iter_mut().skip(level + 1) {
                *c = 0;
            }
            counters[level] += 1;
            let marker = if ordered {
                if level % 3 == 1 {
                    format!("{}.", alpha(counters[level]))
                } else {
                    format!("{}.", counters[level])
                }
            } else {
                ["•", "◦", "▪"][level % 3].to_string()
            };
            let indent = 22.0 + level as f64 * 18.0;
            let runs = to_runs(&text, false);
            let width = self.content_w() - indent;
            let lines = self.wrap(&runs, size, width);
            self.ensure(lh);
            let mw = self.fonts.width(0, &marker, size);
            let gids = self.fonts.encode(0, &marker);
            let y = self.y - size;
            let mx = self.ml + indent - 6.0 - mw;
            self.page().ops.push(Op::Text { style: 0, size, x: mx, y, color: BLACK, gids });
            let n = lines.len();
            for (i, l) in lines.iter().enumerate() {
                self.ensure(lh);
                let y = self.y - size;
                let x0 = self.ml + indent;
                self.draw_line(l, x0, y, width, Align::Left, i + 1 == n);
                self.y -= lh;
            }
            self.y -= 2.0;
        }
        self.y -= 5.0;
    }

    fn code_block(&mut self, text: &str) {
        let size = 9.0;
        let lh = size * 1.3;
        let width = self.content_w() - 12.0;
        let mut all: Vec<Line> = Vec::new();
        for src in text.replace('\t', "    ").split('\n') {
            all.extend(self.wrap_pre(src.trim_end_matches('\r'), size, width));
        }
        self.y -= 2.0;
        for l in all {
            self.ensure(lh);
            let top = self.y;
            let (x, cw) = (self.ml, self.content_w());
            self.rect_fill(x, top - lh, cw, lh, (0.95, 0.95, 0.95));
            let y = top - size - 0.5;
            self.draw_line(&l, x + 6.0, y, width, Align::Left, true);
            self.y -= lh;
        }
        self.y -= 8.0;
    }

    /// Wrap preformatted text (keeps spaces) by characters.
    fn wrap_pre(&self, src: &str, size: f64, width: f64) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut cur = Line::default();
        let mut buf = String::new();
        let mut bw = 0.0;
        for ch in src.chars() {
            if is_skippable(ch) {
                continue;
            }
            let cw = self.fonts.width(0, &ch.to_string(), size);
            if cur.width + bw + cw > width && (!buf.is_empty() || !cur.pieces.is_empty()) {
                if !buf.is_empty() {
                    cur.pieces.push(plain_piece(std::mem::take(&mut buf), bw, size));
                    cur.width += bw;
                    bw = 0.0;
                }
                lines.push(std::mem::take(&mut cur));
            }
            buf.push(ch);
            bw += cw;
        }
        if !buf.is_empty() {
            cur.pieces.push(plain_piece(buf, bw, size));
            cur.width += bw;
        }
        lines.push(cur);
        lines
    }

    fn image(&mut self, b: &crate::spec::ImageBlock, opts: &RenderOptions) -> Result<()> {
        let li = load_image(&b.source, opts)?;
        let max_w = self.content_w();
        let max_h = self.h - self.mt - self.mb - 30.0;
        // `width_px: 0` means "natural size", not an invisible zero-size picture.
        let mut w = b.width_px.filter(|p| *p > 0).unwrap_or(li.width) as f64 * 0.75;
        let mut h = w * li.height as f64 / li.width as f64;
        if w > max_w {
            h *= max_w / w;
            w = max_w;
        }
        if h > max_h {
            w *= max_h / h;
            h = max_h;
        }
        let cap_h = if b.caption.is_some() { 18.0 } else { 0.0 };
        self.ensure(h + cap_h + 4.0);
        let idx = self.images.len();
        self.images.push(li);
        self.page().images.push(idx);
        let x = self.ml + (max_w - w) / 2.0;
        let y = self.y - h;
        self.raw(format!("q {w:.2} 0 0 {h:.2} {x:.2} {y:.2} cm /Im{idx} Do Q\n"));
        self.y -= h + 4.0;
        if let Some(c) = &b.caption {
            let runs = vec![RunStyle { text: c.clone(), italic: true, color: GRAY, ..Default::default() }];
            self.paragraph(&runs, 9.5, 0.0, Align::Center, 6.0, 0.0);
        } else {
            self.y -= 6.0;
        }
        Ok(())
    }

    fn table(&mut self, t: &TableBlock) {
        let size = 9.5;
        let pad = 4.0;
        let lh = size * 1.3;
        let ncols = t.header.len().max(t.rows.iter().map(|r| r.len()).max().unwrap_or(0));
        if ncols == 0 {
            return;
        }
        let total = self.content_w();
        let empty = Inlines::default();
        let mut all_rows: Vec<(bool, Vec<Vec<RunStyle>>)> = Vec::new();
        if !t.header.is_empty() {
            all_rows.push((true, (0..ncols).map(|c| to_runs(t.header.get(c).unwrap_or(&empty), true)).collect()));
        }
        for r in &t.rows {
            all_rows.push((false, (0..ncols).map(|c| to_runs(r.get(c).unwrap_or(&empty), false)).collect()));
        }
        let mut min_w = vec![0.0f64; ncols];
        let mut want = vec![0.0f64; ncols];
        for (_, row) in &all_rows {
            for (c, runs) in row.iter().enumerate() {
                for tok in self.tokenize(runs, size) {
                    if let Tok::Word(_, w) = tok {
                        min_w[c] = min_w[c].max(w);
                    }
                }
                let full: f64 =
                    runs.iter().map(|r| self.fonts.width(style_idx(r.bold, r.italic), &r.text.replace('\n', " "), size)).sum();
                want[c] = want[c].max(full);
            }
        }
        for c in 0..ncols {
            min_w[c] += 2.0 * pad + 1.0;
            want[c] = (want[c] + 2.0 * pad + 1.0).max(min_w[c]);
        }
        let widths: Vec<f64> = if t.column_widths.len() == ncols && t.column_widths.iter().all(|w| *w > 0.0) {
            let s: f64 = t.column_widths.iter().sum();
            t.column_widths.iter().map(|w| w / s * total).collect()
        } else {
            let sum_want: f64 = want.iter().sum();
            let sum_min: f64 = min_w.iter().sum();
            if sum_want <= total {
                let extra = total - sum_want;
                want.iter().map(|w| w + extra * w / sum_want).collect()
            } else if sum_min >= total {
                min_w.iter().map(|w| w / sum_min * total).collect()
            } else {
                // water-filling: narrow columns keep their natural width, wide ones share the rest
                let mut order: Vec<usize> = (0..ncols).collect();
                order.sort_by(|a, b| want[*a].partial_cmp(&want[*b]).unwrap_or(std::cmp::Ordering::Equal));
                let mut out = vec![0.0; ncols];
                let mut remaining = total;
                let mut left = ncols;
                let mut idx = 0;
                while idx < order.len() {
                    let c = order[idx];
                    if want[c] <= remaining / left as f64 {
                        out[c] = want[c];
                        remaining -= want[c];
                        left -= 1;
                        idx += 1;
                    } else {
                        break;
                    }
                }
                let rest: f64 = order[idx..].iter().map(|c| want[*c]).sum();
                for c in &order[idx..] {
                    out[*c] = (remaining * want[*c] / rest).max(min_w[*c]);
                }
                let sum: f64 = out.iter().sum();
                if sum > total {
                    // min-width clamps overshot: shrink the flexible columns
                    let flex_idx: Vec<usize> = order[idx..].to_vec();
                    let over = sum - total;
                    let flex_sum: f64 = flex_idx.iter().map(|c| out[*c] - min_w[*c]).sum();
                    if flex_sum > 0.0 {
                        for c in flex_idx {
                            out[c] -= over * (out[c] - min_w[c]) / flex_sum;
                        }
                    }
                }
                out
            }
        };

        // The header repeats on every page a table continues on, but only when it is short: a
        // header taller than the room left for rows would leave no line for the row it heads,
        // and the row would start one fresh page after another without end.
        let page_usable = self.h - self.mt - self.mb;
        let header_row: Option<Vec<Vec<RunStyle>>> = all_rows.first().filter(|r| r.0).map(|r| r.1.clone()).filter(|h| {
            let lines = h.iter().enumerate().map(|(c, runs)| self.wrap(runs, size, widths[c] - 2.0 * pad).len()).max().unwrap_or(1);
            lines as f64 * lh + 2.0 * pad <= page_usable / 3.0
        });
        let mut first = true;
        for (is_head, row) in &all_rows {
            let laid: Vec<Vec<Line>> =
                row.iter().enumerate().map(|(c, runs)| self.wrap(runs, size, widths[c] - 2.0 * pad)).collect();
            self.draw_row(&laid, &widths, *is_head, size, lh, pad, header_row.as_ref(), first);
            first = false;
        }
        if let Some(cap) = &t.caption {
            let runs = vec![RunStyle { text: cap.clone(), italic: true, color: GRAY, ..Default::default() }];
            self.y -= 4.0;
            self.paragraph(&runs, 9.0, 0.0, Align::Center, 8.0, 0.0);
        } else {
            self.y -= 10.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &mut self,
        laid: &[Vec<Line>],
        widths: &[f64],
        is_head: bool,
        size: f64,
        lh: f64,
        pad: f64,
        header: Option<&Vec<Vec<RunStyle>>>,
        first: bool,
    ) {
        let max_lines = laid.iter().map(|l| l.len()).max().unwrap_or(1).max(1);
        let full_h = max_lines as f64 * lh + 2.0 * pad;
        let page_usable = self.h - self.mt - self.mb;
        // the whole row fits on a fresh page but not here: break before the row
        if full_h <= page_usable && self.y - full_h < self.mb && !self.at_page_top() {
            self.new_page();
            if !is_head && !first {
                if let Some(h) = header {
                    self.draw_header(h, widths, size, lh, pad);
                }
            }
        }
        let mut done = 0usize;
        while done < max_lines {
            let avail = self.y - self.mb;
            let fit = (((avail - 2.0 * pad) / lh).floor() as i64).max(0) as usize;
            if fit == 0 {
                self.new_page();
                if !is_head {
                    if let Some(h) = header {
                        self.draw_header(h, widths, size, lh, pad);
                    }
                }
                continue;
            }
            let take = fit.min(max_lines - done);
            let h = take as f64 * lh + 2.0 * pad;
            let top = self.y;
            let mut x = self.ml;
            for (c, w) in widths.iter().enumerate() {
                if is_head {
                    self.rect_fill(x, top - h, *w, h, (0.85, 0.89, 0.95));
                }
                self.rect_stroke(x, top - h, *w, h, (0.56, 0.66, 0.86));
                if let Some(lines) = laid.get(c) {
                    for (k, l) in lines.iter().enumerate().skip(done).take(take) {
                        let y = top - pad - (k - done) as f64 * lh - size;
                        self.draw_line(l, x + pad, y, w - 2.0 * pad, Align::Left, true);
                    }
                }
                x += w;
            }
            self.y -= h;
            done += take;
        }
    }

    fn draw_header(&mut self, header: &[Vec<RunStyle>], widths: &[f64], size: f64, lh: f64, pad: f64) {
        let laid: Vec<Vec<Line>> = header.iter().enumerate().map(|(c, r)| self.wrap(r, size, widths[c] - 2.0 * pad)).collect();
        self.draw_row(&laid, widths, true, size, lh, pad, None, true);
    }

    /// Stamp header / footer text onto an already laid-out page.
    fn stamp(&mut self, pi: usize, text: &str, y: f64, align: Align, total: usize) {
        let t = text.replace("{pages}", &total.to_string()).replace("{page}", &(pi + 1).to_string());
        let runs = vec![RunStyle { text: t, color: GRAY, ..Default::default() }];
        let lines = self.wrap(&runs, 9.0, self.content_w());
        let saved = self.cur;
        self.cur = pi;
        if let Some(l) = lines.first() {
            let (x0, w) = (self.ml, self.content_w());
            self.draw_line(l, x0, y, w, align, true);
        }
        self.cur = saved;
    }
}

fn plain_piece(text: String, w: f64, size: f64) -> Piece {
    Piece { text, style: 0, w, size, color: BLACK, link: None, underline: false, code: false }
}

fn same_style(a: &Piece, b: &Piece) -> bool {
    a.style == b.style && a.size == b.size && a.color == b.color && a.link == b.link && a.underline == b.underline && a.code == b.code
}

fn trim_trailing_space(l: &mut Line) {
    while let Some(last) = l.pieces.last() {
        if last.text.trim().is_empty() {
            l.width -= last.w;
            l.pieces.pop();
        } else {
            break;
        }
    }
}

fn alpha(n: usize) -> String {
    let mut n = n.max(1);
    let mut s = String::new();
    while n > 0 {
        n -= 1;
        s.insert(0, (b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    s
}

fn to_runs(i: &Inlines, force_bold: bool) -> Vec<RunStyle> {
    i.runs()
        .into_iter()
        .map(|r| RunStyle {
            text: r.text,
            bold: r.bold || force_bold,
            italic: r.italic,
            underline: r.underline,
            code: r.code,
            color: if r.link.is_some() {
                BLUE
            } else {
                r.color.as_deref().and_then(valid_hex_color).map(hex_rgb).unwrap_or(BLACK)
            },
            link: r.link.filter(|u| is_safe_url(u)),
        })
        .collect()
}

fn hex_rgb(h: String) -> Rgb {
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0) as f32 / 255.0;
    (p(0), p(2), p(4))
}

// ------------------------------------------------------------------ render

pub fn render_pdf(spec: &DocumentSpec, opts: &RenderOptions) -> Result<Rendered> {
    let spec = crate::markdown::resolve(spec, opts)?;
    let mut d = Doc::new(spec.landscape)?;
    let mut n_images = 0;
    let mut n_tables = 0;

    if spec.show_title && !spec.title.trim().is_empty() {
        let runs = vec![RunStyle { text: spec.title.clone(), bold: true, color: HEAD, ..Default::default() }];
        d.paragraph(&runs, 24.0, 0.0, Align::Left, 10.0, 0.0);
    }
    for block in &spec.blocks {
        match block {
            Block::Heading { level, text } => {
                let l = (*level).clamp(1, 6) as usize;
                let size = [20.0, 16.0, 13.5, 12.0, 11.5, 11.0][l - 1];
                let mut runs = to_runs(text, true);
                for r in &mut runs {
                    if r.link.is_none() {
                        r.color = HEAD;
                    }
                }
                if !d.at_page_top() {
                    d.y -= if l <= 2 { 10.0 } else { 6.0 };
                }
                d.paragraph(&runs, size, 0.0, Align::Left, 6.0, 40.0);
            }
            Block::Paragraph { text, align } => {
                let runs = to_runs(text, false);
                d.paragraph(&runs, 11.0, 0.0, *align, 7.0, 0.0);
            }
            Block::List { ordered, items } => d.list(*ordered, items),
            Block::Table(t) => {
                n_tables += 1;
                d.table(t)
            }
            Block::Image(b) => {
                n_images += 1;
                d.image(b, opts)?
            }
            Block::Code { text } => d.code_block(text),
            Block::PageBreak => {
                if !d.at_page_top() {
                    d.new_page();
                }
            }
        }
    }

    let total_pages = d.pages.len();
    for pi in 0..total_pages {
        if let Some(h) = spec.header.as_deref().filter(|s| !s.is_empty()) {
            let y = d.h - 36.0;
            d.stamp(pi, h, y, Align::Right, total_pages);
        }
        if let Some(f) = spec.footer.as_deref().filter(|s| !s.is_empty()) {
            d.stamp(pi, f, 30.0, Align::Center, total_pages);
        }
    }

    let bytes = write_pdf(&mut d, &spec)?;
    Ok(Rendered { bytes, ext: "pdf", summary: format!("PDF, {total_pages} pages, {n_tables} tables, {n_images} images") })
}

// ----------------------------------------------------------------- writer

struct W {
    buf: Vec<u8>,
    offsets: Vec<usize>,
}

impl W {
    fn new() -> Self {
        let mut buf = b"%PDF-1.7\n%".to_vec();
        buf.extend_from_slice(&[0xE2, 0xE3, 0xCF, 0xD3, b'\n']);
        Self { buf, offsets: Vec::new() }
    }
    fn reserve(&mut self) -> usize {
        self.offsets.push(0);
        self.offsets.len()
    }
    fn obj_at(&mut self, id: usize, body: &str) {
        self.offsets[id - 1] = self.buf.len();
        self.buf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    fn obj(&mut self, body: &str) -> usize {
        let id = self.reserve();
        self.obj_at(id, body);
        id
    }
    fn stream(&mut self, dict: &str, data: &[u8], compress: bool) -> usize {
        let payload: Vec<u8>;
        let (filter, data) = if compress {
            let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
            let _ = e.write_all(data);
            payload = e.finish().unwrap_or_default();
            (" /Filter /FlateDecode", &payload[..])
        } else {
            ("", data)
        };
        let id = self.reserve();
        self.offsets[id - 1] = self.buf.len();
        self.buf.extend_from_slice(format!("{id} 0 obj\n<< {dict}{filter} /Length {} >>\nstream\n", data.len()).as_bytes());
        self.buf.extend_from_slice(data);
        self.buf.extend_from_slice(b"\nendstream\nendobj\n");
        id
    }
}

fn utf16_hex(s: &str) -> String {
    let mut o = String::from("<FEFF");
    for u in s.encode_utf16() {
        let _ = write!(o, "{u:04X}");
    }
    o.push('>');
    o
}

/// PDF URI actions are 7-bit ASCII: percent-encode the rest (`.../wiki/İstanbul`) instead of
/// letting `pdf_str` drop those characters and break the link.
fn uri_ascii(u: &str) -> String {
    let mut o = String::with_capacity(u.len());
    for c in u.trim().chars() {
        if c.is_ascii_graphic() {
            o.push(c);
        } else {
            let mut b = [0u8; 4];
            for byte in c.encode_utf8(&mut b).bytes() {
                let _ = write!(o, "%{byte:02X}");
            }
        }
    }
    o
}

fn pdf_str(s: &str) -> String {
    let mut o = String::from("(");
    for c in s.chars() {
        match c {
            '(' | ')' | '\\' => {
                o.push('\\');
                o.push(c);
            }
            c if c.is_ascii() && !c.is_control() => o.push(c),
            _ => {}
        }
    }
    o.push(')');
    o
}

fn write_pdf(d: &mut Doc, spec: &DocumentSpec) -> Result<Vec<u8>> {
    let mut remaps: Vec<Option<subsetter::GlyphRemapper>> = Vec::new();
    for f in &d.fonts.faces {
        if f.used.is_empty() {
            remaps.push(None);
            continue;
        }
        let mut m = subsetter::GlyphRemapper::new();
        m.remap(0);
        for g in f.used.keys() {
            m.remap(*g);
        }
        remaps.push(Some(m));
    }

    let mut w = W::new();
    let catalog_id = w.reserve();
    let pages_id = w.reserve();
    let info_id = w.reserve();

    let lang = spec.language.clone().unwrap_or_else(|| "en-US".into());
    w.obj_at(
        info_id,
        &format!(
            "<< /Title {} /Author {} /Producer (Polymind artifact studio) /CreationDate (D:{}) >>",
            utf16_hex(&spec.title),
            utf16_hex(spec.author.as_deref().unwrap_or("Polymind")),
            chrono::Utc::now().format("%Y%m%d%H%M%S")
        ),
    );

    // fonts
    let mut font_objs: [Option<usize>; 4] = [None; 4];
    for (si, f) in d.fonts.faces.iter().enumerate() {
        let Some(remap) = &remaps[si] else { continue };
        let sub = subsetter::subset(FONT_FILES[si], 0, remap)
            .map_err(|e| ArtifactError::Render(format!("font subset: {e:?}")))?;
        let ff = w.stream(&format!("/Length1 {}", sub.len()), &sub, true);
        let upem = f.upem;
        let bb = f.face.global_bounding_box();
        let sc = |v: i16| (v as f64 * 1000.0 / upem).round() as i64;
        let name = format!(
            "AAAAA{}+DejaVuSans{}",
            (b'A' + si as u8) as char,
            ["", "-Bold", "-Oblique", "-BoldOblique"][si]
        );
        let fd = w.obj(&format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags {} /FontBBox [{} {} {} {}] /ItalicAngle {} /Ascent {} /Descent {} /CapHeight {} /StemV {} /FontFile2 {ff} 0 R >>",
            32 | if si & 2 != 0 { 64 } else { 0 },
            sc(bb.x_min),
            sc(bb.y_min),
            sc(bb.x_max),
            sc(bb.y_max),
            f.face.italic_angle(),
            sc(f.face.ascender()),
            sc(f.face.descender()),
            f.face.capital_height().map(sc).unwrap_or(729),
            if si & 1 != 0 { 140 } else { 80 }
        ));
        let mut wmap: BTreeMap<u16, i64> = BTreeMap::new();
        for old in remap.remapped_gids() {
            let adv = f.face.glyph_hor_advance(ttf_parser::GlyphId(old)).unwrap_or(0) as f64;
            wmap.insert(remap.get(old).unwrap_or(0), (adv * 1000.0 / upem).round() as i64);
        }
        let mut wa = String::from("[");
        for (g, wd) in &wmap {
            let _ = write!(wa, "{g} [{wd}] ");
        }
        wa.push(']');
        let cid = w.obj(&format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {fd} 0 R /DW 600 /W {wa} /CIDToGIDMap /Identity >>"
        ));
        let mut cm = String::from(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /Adobe-Identity-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange\n",
        );
        let entries: Vec<(u16, char)> = f.used.iter().map(|(old, ch)| (remap.get(*old).unwrap_or(0), *ch)).collect();
        for chunk in entries.chunks(100) {
            let _ = writeln!(cm, "{} beginbfchar", chunk.len());
            for (g, ch) in chunk {
                let mut hex = String::new();
                let mut b = [0u16; 2];
                for u in ch.encode_utf16(&mut b) {
                    let _ = write!(hex, "{u:04X}");
                }
                let _ = writeln!(cm, "<{g:04X}> <{hex}>");
            }
            cm.push_str("endbfchar\n");
        }
        cm.push_str("endcmap CMapName currentdict /CMap defineresource pop end end");
        let tu = w.stream("", cm.as_bytes(), true);
        let t0 = w.obj(&format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{cid} 0 R] /ToUnicode {tu} 0 R >>"
        ));
        font_objs[si] = Some(t0);
    }

    // images
    let mut image_objs: Vec<usize> = Vec::new();
    for im in &d.images {
        image_objs.push(write_image(&mut w, im)?);
    }

    // pages
    let font_res: String = font_objs
        .iter()
        .enumerate()
        .filter_map(|(i, o)| o.map(|id| format!("/F{i} {id} 0 R")))
        .collect::<Vec<_>>()
        .join(" ");
    let (pw, ph) = (d.w, d.h);
    let mut page_ids = Vec::new();
    for page in &d.pages {
        let mut cs = String::new();
        for op in &page.ops {
            match op {
                Op::Raw(s) => cs.push_str(s),
                Op::Text { style, size, x, y, color, gids } => {
                    if gids.is_empty() {
                        continue;
                    }
                    let remap = remaps[*style].as_ref();
                    let mut hex = String::with_capacity(gids.len() * 4);
                    for g in gids {
                        let ng = remap.and_then(|r| r.get(*g)).unwrap_or(0);
                        let _ = write!(hex, "{ng:04X}");
                    }
                    let _ = writeln!(
                        cs,
                        "BT {:.3} {:.3} {:.3} rg /F{} {:.2} Tf {:.2} {:.2} Td <{}> Tj ET",
                        color.0, color.1, color.2, style, size, x, y, hex
                    );
                }
            }
        }
        let content = w.stream("", cs.as_bytes(), true);
        let mut annot_ids = Vec::new();
        for a in &page.annots {
            annot_ids.push(w.obj(&format!(
                "<< /Type /Annot /Subtype /Link /Rect [{:.2} {:.2} {:.2} {:.2}] /Border [0 0 0] /A << /S /URI /URI {} >> >>",
                a.rect[0],
                a.rect[1],
                a.rect[2],
                a.rect[3],
                pdf_str(&uri_ascii(&a.url))
            )));
        }
        let xobj: String = page.images.iter().map(|i| format!("/Im{} {} 0 R", i, image_objs[*i])).collect::<Vec<_>>().join(" ");
        let annots = if annot_ids.is_empty() {
            String::new()
        } else {
            format!(" /Annots [{}]", annot_ids.iter().map(|i| format!("{i} 0 R")).collect::<Vec<_>>().join(" "))
        };
        page_ids.push(w.obj(&format!(
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /Font << {font_res} >> /XObject << {xobj} >> >> /Contents {content} 0 R{annots} >>"
        )));
    }
    let kids = page_ids.iter().map(|i| format!("{i} 0 R")).collect::<Vec<_>>().join(" ");
    w.obj_at(pages_id, &format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", page_ids.len()));
    w.obj_at(
        catalog_id,
        &format!(
            "<< /Type /Catalog /Pages {pages_id} 0 R /ViewerPreferences << /DisplayDocTitle true >> /Lang {} >>",
            pdf_str(&lang)
        ),
    );

    let xref_off = w.buf.len();
    let n = w.offsets.len() + 1;
    let mut x = format!("xref\n0 {n}\n0000000000 65535 f \n");
    for off in &w.offsets {
        let _ = writeln!(x, "{off:010} 00000 n ");
    }
    let _ = write!(x, "trailer\n<< /Size {n} /Root {catalog_id} 0 R /Info {info_id} 0 R >>\nstartxref\n{xref_off}\n%%EOF\n");
    w.buf.extend_from_slice(x.as_bytes());
    Ok(w.buf)
}

fn write_image(w: &mut W, li: &LoadedImage) -> Result<usize> {
    use image::ImageDecoder;
    if li.format == ImgFormat::Jpeg {
        if let Ok(dec) = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&li.bytes)) {
            let cs = match dec.color_type() {
                image::ColorType::L8 => Some("/DeviceGray"),
                image::ColorType::Rgb8 => Some("/DeviceRGB"),
                _ => None,
            };
            if let Some(cs) = cs {
                return Ok(w.stream(
                    &format!(
                        "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {cs} /BitsPerComponent 8 /Filter /DCTDecode",
                        li.width, li.height
                    ),
                    &li.bytes,
                    false,
                ));
            }
        }
    }
    let dynimg = image::load_from_memory(&li.bytes).map_err(|e| ArtifactError::Invalid(format!("image decode: {e}")))?;
    let rgba = dynimg.to_rgba8();
    let (iw, ih) = rgba.dimensions();
    let mut rgb = Vec::with_capacity((iw * ih * 3) as usize);
    let mut alpha = Vec::with_capacity((iw * ih) as usize);
    let mut has_alpha = false;
    for px in rgba.pixels() {
        rgb.extend_from_slice(&px.0[..3]);
        alpha.push(px.0[3]);
        if px.0[3] != 255 {
            has_alpha = true;
        }
    }
    let smask = if has_alpha {
        Some(w.stream(
            &format!("/Type /XObject /Subtype /Image /Width {iw} /Height {ih} /ColorSpace /DeviceGray /BitsPerComponent 8"),
            &alpha,
            true,
        ))
    } else {
        None
    };
    let sm = smask.map(|i| format!(" /SMask {i} 0 R")).unwrap_or_default();
    Ok(w.stream(
        &format!("/Type /XObject /Subtype /Image /Width {iw} /Height {ih} /ColorSpace /DeviceRGB /BitsPerComponent 8{sm}"),
        &rgb,
        true,
    ))
}
