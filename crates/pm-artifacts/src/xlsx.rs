//! XLSX renderer (rust_xlsxwriter): sheets, typed cells, formulas, number formats, widths,
//! freeze panes, autofilter, merges and charts.

use rust_xlsxwriter::{
    Chart, ChartType, DocProperties, ExcelDateTime, Format, FormatAlign, FormatBorder, Formula, Workbook, Worksheet,
};

use crate::spec::{Align, Cell, CellKind, CellObject, ChartKind, ChartSpec, SheetSpec, WorkbookSpec};
use crate::util::valid_hex_color;
use crate::{ArtifactError, RenderOptions, Rendered, Result};

fn xe(e: rust_xlsxwriter::XlsxError) -> ArtifactError {
    ArtifactError::Render(format!("xlsx: {e}"))
}

pub fn render_xlsx(spec: &WorkbookSpec, _opts: &RenderOptions) -> Result<Rendered> {
    if spec.sheets.is_empty() {
        return Err(ArtifactError::Invalid("workbook needs at least one sheet".into()));
    }
    if spec.sheets.len() > 255 {
        return Err(ArtifactError::Invalid("too many sheets (max 255)".into()));
    }
    let mut wb = Workbook::new();
    let mut props = DocProperties::new().set_author(spec.author.as_deref().unwrap_or("Polymind"));
    if let Some(t) = &spec.title {
        props = props.set_title(t);
    }
    wb.set_properties(&props);

    let mut used_names: Vec<String> = Vec::new();
    let mut n_cells = 0usize;
    let mut n_formulas = 0usize;
    let mut n_charts = 0usize;
    for (i, sh) in spec.sheets.iter().enumerate() {
        let name = unique_sheet_name(&sh.name, i, &used_names);
        used_names.push(name.clone());
        let ws = wb.add_worksheet();
        ws.set_name(&name).map_err(xe)?;
        let (c, f) = write_sheet(ws, sh)?;
        n_cells += c;
        n_formulas += f;
        for ch in &sh.charts {
            let chart = build_chart(&name, ch)?;
            let (r, c) = parse_cell(&ch.anchor).ok_or_else(|| ArtifactError::Invalid(format!("bad chart anchor `{}`", ch.anchor)))?;
            ws.insert_chart(r, c, &chart).map_err(xe)?;
            n_charts += 1;
        }
    }
    let bytes = wb.save_to_buffer().map_err(xe)?;
    Ok(Rendered {
        bytes,
        ext: "xlsx",
        summary: format!(
            "Excel workbook, {} sheet(s) [{}], {} cells, {} formulas, {} charts",
            spec.sheets.len(),
            used_names.join(", "),
            n_cells,
            n_formulas,
            n_charts
        ),
    })
}

/// Sheet names: max 31 chars, none of `[]:*?/\`, no leading/trailing apostrophe, unique (case-insens.).
pub fn unique_sheet_name(raw: &str, idx: usize, used: &[String]) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| if matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') || c.is_control() { '_' } else { c })
        .collect();
    s = s.trim().trim_matches('\'').to_string();
    if s.is_empty() {
        s = format!("Sheet{}", idx + 1);
    }
    let trunc = |s: &str, n: usize| -> String { s.chars().take(n).collect() };
    // Truncation can expose a trailing apostrophe / space, which Excel rejects.
    let tidy = |s: String| -> String { s.trim_end().trim_end_matches('\'').trim_end().to_string() };
    let mut name = tidy(trunc(&s, 31));
    if name.is_empty() {
        name = format!("Sheet{}", idx + 1);
    }
    let mut k = 2;
    while used.iter().any(|u| u.to_lowercase() == name.to_lowercase()) || name.eq_ignore_ascii_case("history") {
        let suffix = format!(" ({k})");
        name = format!("{}{}", tidy(trunc(&s, 31 - suffix.chars().count())), suffix);
        k += 1;
    }
    name
}

fn rgb(s: &str) -> Option<u32> {
    valid_hex_color(s).and_then(|h| u32::from_str_radix(&h, 16).ok())
}

fn write_sheet(ws: &mut Worksheet, sh: &SheetSpec) -> Result<(usize, usize)> {
    let mut n_cells = 0;
    let mut n_formulas = 0;
    let mut max_cols = 0usize;
    let mut widths: Vec<f64> = Vec::new();

    if sh.rows.len() > 1_048_576 {
        return Err(ArtifactError::Invalid("too many rows".into()));
    }
    for (r, row) in sh.rows.iter().enumerate() {
        if row.len() > 16_384 {
            return Err(ArtifactError::Invalid("too many columns".into()));
        }
        max_cols = max_cols.max(row.len());
        if widths.len() < row.len() {
            widths.resize(row.len(), 0.0);
        }
        for (c, cell) in row.iter().enumerate() {
            let is_header = sh.header && r == 0;
            let (len, formula) = write_cell(ws, r as u32, c as u16, cell, is_header)?;
            if !matches!(cell, Cell::Null(())) {
                n_cells += 1;
            }
            if formula {
                n_formulas += 1;
            }
            widths[c] = widths[c].max(len);
        }
    }
    // widths
    // `widths` has exactly `max_cols` entries (resized above).
    for (c, &auto) in widths.iter().enumerate() {
        let w = match sh.column_widths.get(c) {
            Some(w) if *w > 0.0 => w.min(255.0),
            _ => (auto + 2.0).clamp(8.0, 60.0),
        };
        ws.set_column_width(c as u16, w).map_err(xe)?;
    }
    if sh.freeze_rows > 0 || sh.freeze_cols > 0 {
        let rows = sh.freeze_rows.min(1_048_575);
        let cols = sh.freeze_cols.min(16_383) as u16;
        ws.set_freeze_panes(rows, cols).map_err(xe)?;
    } else if sh.header && sh.rows.len() > 1 {
        ws.set_freeze_panes(1, 0).map_err(xe)?;
    }
    if sh.autofilter && !sh.rows.is_empty() && max_cols > 0 {
        ws.autofilter(0, 0, (sh.rows.len() - 1) as u32, (max_cols - 1) as u16).map_err(xe)?;
    }
    for m in &sh.merges {
        let (a, b) = m.split_once(':').ok_or_else(|| ArtifactError::Invalid(format!("bad merge range `{m}`")))?;
        let (ra, ca) = parse_cell(a).ok_or_else(|| ArtifactError::Invalid(format!("bad merge range `{m}`")))?;
        let (rb, cb) = parse_cell(b).ok_or_else(|| ArtifactError::Invalid(format!("bad merge range `{m}`")))?;
        // accept reversed corners (`C3:A1`)
        let (r1, c1, r2, c2) = (ra.min(rb), ca.min(cb), ra.max(rb), ca.max(cb));
        if r1 == r2 && c1 == c2 {
            return Err(ArtifactError::Invalid(format!("merge range `{m}` must span more than one cell")));
        }
        // Merge empty, then rewrite the top-left cell with its own type (number, date, formula,
        // bool, text): merging with a string would turn numbers into text and drop formulas.
        let fmt = Format::new().set_align(FormatAlign::Center).set_bold();
        ws.merge_range(r1, c1, r2, c2, "", &fmt).map_err(xe)?;
        if let Some(cell) = sh.rows.get(r1 as usize).and_then(|r| r.get(c1 as usize)) {
            if !matches!(cell, Cell::Null(())) {
                write_cell_with(ws, r1, c1, cell, fmt, false)?;
            }
        }
    }
    Ok((n_cells, n_formulas))
}

/// Returns (display length for auto width, was_formula).
fn write_cell(ws: &mut Worksheet, r: u32, c: u16, cell: &Cell, header: bool) -> Result<(f64, bool)> {
    let mut base = Format::new();
    if header {
        base = base
            .set_bold()
            .set_background_color(rust_xlsxwriter::Color::RGB(0xD9E2F3))
            .set_border(FormatBorder::Thin)
            .set_text_wrap();
    }
    write_cell_with(ws, r, c, cell, base, header)
}

/// Write one cell on top of `base`; a null cell is written as a styled blank only if `header`.
fn write_cell_with(ws: &mut Worksheet, r: u32, c: u16, cell: &Cell, base: Format, header: bool) -> Result<(f64, bool)> {
    match cell {
        Cell::Null(()) => {
            if header {
                ws.write_blank(r, c, &base).map_err(xe)?;
            }
            Ok((0.0, false))
        }
        Cell::Bool(b) => {
            ws.write_boolean_with_format(r, c, *b, &base).map_err(xe)?;
            Ok((5.0, false))
        }
        Cell::Number(n) => {
            ws.write_number_with_format(r, c, *n, &base).map_err(xe)?;
            Ok((12.0, false))
        }
        Cell::Text(t) => {
            if let Some(f) = t.strip_prefix('=').filter(|f| !f.trim().is_empty()) {
                ws.write_formula_with_format(r, c, Formula::new(f), &base).map_err(xe)?;
                Ok((12.0, true))
            } else {
                write_text(ws, r, c, t, &base)?;
                Ok((longest_line(t), false))
            }
        }
        Cell::Object(o) => write_object(ws, r, c, o, base),
    }
}

fn write_text(ws: &mut Worksheet, r: u32, c: u16, t: &str, fmt: &Format) -> Result<()> {
    // Excel limit: 32767 chars per cell.
    let t: String = if t.chars().count() > 32_767 { t.chars().take(32_767).collect() } else { t.to_string() };
    ws.write_string_with_format(r, c, &t, fmt).map_err(xe)?;
    Ok(())
}

fn longest_line(t: &str) -> f64 {
    t.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f64
}

fn write_object(ws: &mut Worksheet, r: u32, c: u16, o: &CellObject, mut fmt: Format) -> Result<(f64, bool)> {
    if o.bold {
        fmt = fmt.set_bold();
    }
    if o.italic {
        fmt = fmt.set_italic();
    }
    if let Some(col) = o.color.as_deref().and_then(rgb) {
        fmt = fmt.set_font_color(rust_xlsxwriter::Color::RGB(col));
    }
    if let Some(bg) = o.bg.as_deref().and_then(rgb) {
        fmt = fmt.set_background_color(rust_xlsxwriter::Color::RGB(bg));
    }
    if o.wrap {
        fmt = fmt.set_text_wrap();
    }
    if o.border {
        fmt = fmt.set_border(FormatBorder::Thin);
    }
    if let Some(a) = o.align {
        fmt = fmt.set_align(match a {
            Align::Left | Align::Justify => FormatAlign::Left,
            Align::Center => FormatAlign::Center,
            Align::Right => FormatAlign::Right,
        });
    }
    if let Some(nf) = &o.format {
        fmt = fmt.set_num_format(nf);
    }

    if let Some(f) = &o.formula {
        let f = f.trim().trim_start_matches('=');
        if f.is_empty() {
            return Err(ArtifactError::Invalid("empty formula".into()));
        }
        let mut formula = Formula::new(f);
        if let Some(res) = o.result {
            formula = formula.set_result(res.to_string());
        }
        ws.write_formula_with_format(r, c, formula, &fmt).map_err(xe)?;
        return Ok((12.0, true));
    }
    if let Some(t) = &o.text {
        write_text(ws, r, c, t, &fmt)?;
        return Ok((longest_line(t), false));
    }
    let v = o.value.as_ref().unwrap_or(&serde_json::Value::Null);
    match (o.kind, v) {
        (Some(kind), serde_json::Value::String(s)) => {
            let dt = ExcelDateTime::parse_from_str(s.trim())
                .map_err(|e| ArtifactError::Invalid(format!("bad date `{s}` ({e})")))?;
            if o.format.is_none() {
                fmt = fmt.set_num_format(if kind == CellKind::Date { "yyyy-mm-dd" } else { "yyyy-mm-dd hh:mm" });
            }
            ws.write_datetime_with_format(r, c, &dt, &fmt).map_err(xe)?;
            Ok((if kind == CellKind::Date { 12.0 } else { 17.0 }, false))
        }
        (_, serde_json::Value::Number(n)) => {
            ws.write_number_with_format(r, c, n.as_f64().unwrap_or(0.0), &fmt).map_err(xe)?;
            Ok((12.0, false))
        }
        (_, serde_json::Value::Bool(b)) => {
            ws.write_boolean_with_format(r, c, *b, &fmt).map_err(xe)?;
            Ok((5.0, false))
        }
        (_, serde_json::Value::String(s)) => {
            if let Some(f) = s.strip_prefix('=').filter(|f| !f.trim().is_empty()) {
                ws.write_formula_with_format(r, c, Formula::new(f), &fmt).map_err(xe)?;
                return Ok((12.0, true));
            }
            write_text(ws, r, c, s, &fmt)?;
            Ok((longest_line(s), false))
        }
        (_, serde_json::Value::Null) => {
            ws.write_blank(r, c, &fmt).map_err(xe)?;
            Ok((0.0, false))
        }
        _ => Err(ArtifactError::Invalid("cell `value` must be a number, string, bool or null".into())),
    }
}

/// `A1` -> (row, col) zero-based.
pub fn parse_cell(s: &str) -> Option<(u32, u16)> {
    let s = s.trim().replace('$', "");
    let letters: String = s.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits: String = s.chars().skip(letters.len()).collect();
    if letters.is_empty() || digits.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut col: u32 = 0;
    for ch in letters.to_ascii_uppercase().bytes() {
        col = col * 26 + (ch - b'A' + 1) as u32;
    }
    let row: u32 = digits.parse().ok()?;
    if row == 0 || row > 1_048_576 || col == 0 || col > 16_384 {
        return None;
    }
    Some((row - 1, (col - 1) as u16))
}

/// `B2:B13` -> (r1, c1, r2, c2).
pub fn parse_range(s: &str) -> Option<(u32, u16, u32, u16)> {
    let s = s.trim();
    let s = s.rsplit('!').next().unwrap_or(s);
    match s.split_once(':') {
        Some((a, b)) => {
            let (r1, c1) = parse_cell(a)?;
            let (r2, c2) = parse_cell(b)?;
            Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
        }
        None => {
            let (r, c) = parse_cell(s)?;
            Some((r, c, r, c))
        }
    }
}

fn build_chart(sheet: &str, ch: &ChartSpec) -> Result<Chart> {
    let kind = match ch.kind {
        ChartKind::Column => ChartType::Column,
        ChartKind::Bar => ChartType::Bar,
        ChartKind::Line => ChartType::Line,
        ChartKind::Pie => ChartType::Pie,
        ChartKind::Area => ChartType::Area,
        ChartKind::Scatter => ChartType::Scatter,
    };
    if ch.series.is_empty() {
        return Err(ArtifactError::Invalid("chart needs at least one series".into()));
    }
    let mut chart = Chart::new(kind);
    for s in &ch.series {
        let (r1, c1, r2, c2) =
            parse_range(&s.values).ok_or_else(|| ArtifactError::Invalid(format!("bad series range `{}`", s.values)))?;
        let series = chart.add_series();
        series.set_values((sheet, r1, c1, r2, c2));
        if let Some(cat) = &ch.categories {
            let (a, b, c, d) = parse_range(cat).ok_or_else(|| ArtifactError::Invalid(format!("bad categories range `{cat}`")))?;
            series.set_categories((sheet, a, b, c, d));
        }
        if let Some(n) = &s.name {
            series.set_name(n);
        }
    }
    if let Some(t) = &ch.title {
        chart.title().set_name(t);
    }
    if !matches!(ch.kind, ChartKind::Pie) {
        if let Some(t) = &ch.x_axis_title {
            chart.x_axis().set_name(t);
        }
        if let Some(t) = &ch.y_axis_title {
            chart.y_axis().set_name(t);
        }
    }
    chart.set_width(ch.width_px.unwrap_or(640));
    chart.set_height(ch.height_px.unwrap_or(380));
    Ok(chart)
}
