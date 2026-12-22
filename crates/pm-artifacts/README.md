# pm-artifacts — Polymind artifact studio

The model writes a **structured JSON spec**, Rust renders a **real file**. Covers the usual
artifact-studio / chat-action outputs (docx, xlsx, pptx, pdf, calendar `.ics`, email draft).

| Tool                    | Output  | Spec type            | Renderer                                    |
|-------------------------|---------|----------------------|---------------------------------------------|
| `create_document`       | `.docx` | `DocumentSpec`       | `docx-rs`                                   |
| `create_spreadsheet`    | `.xlsx` | `WorkbookSpec`       | `rust_xlsxwriter`                           |
| `create_presentation`   | `.pptx` | `PresentationSpec`   | hand-written OOXML + `zip`                  |
| `create_pdf`            | `.pdf`  | `DocumentSpec`       | own layout engine + PDF writer, DejaVu Sans |
| `create_calendar_event` | `.ics`  | `CalendarEventSpec`  | RFC 5545 generator                          |
| `create_email_draft`    | `.eml`  | `EmailDraftSpec`     | RFC 5322 / MIME generator (`X-Unsent: 1`)   |

`create_document` and `create_pdf` accept either `blocks` or `markdown` (pulldown-cmark; headings, emphasis, links,
nested lists, tables, code, images). Every tool has a JSON Schema (`schemars`) as `ToolSpec::input_schema`;
unknown fields are rejected so typos surface as tool errors the model can fix.

All tools are `RiskLevel::Write` when the output directory is inside the session `cwd`, `WriteExternal` otherwise.
They refuse in plan (`read_only`) mode, write only directly inside the output directory (file names are sanitised,
never overwrite — a second file becomes `name (2).ext`), honour cancellation, and return the path plus a short summary
(`ToolOutput.metadata = {path, bytes, format, summary, kind: "artifact"}`).

## Usage

```rust
use pm_artifacts::artifact_tools;
use pm_types::ToolRegistry;

// relative dirs are resolved against the session cwd at call time
let registry = artifact_tools("artifacts");        // impl ToolRegistry, 6 tools
let tools = registry.list();                       // Vec<Arc<dyn Tool>>; add to CompositeTools
```

Without the tool layer:

```rust
use pm_artifacts::{docx, pdf, xlsx, pptx, ics, eml, DocumentSpec, RenderOptions};
let spec: DocumentSpec = serde_json::from_str(json)?;
let rendered = pdf::render_pdf(&spec, &RenderOptions::with_base(project_dir))?; // bytes, ext, summary
```

`RenderOptions::base_dir` is where image / attachment `path`s resolve; they may not escape it (symlink-safe).
With no base dir only `base64` sources are accepted.

## DocumentSpec (DOCX + PDF)

```json
{
  "filename": "aylik-rapor",
  "title": "Aylık Rapor", "show_title": true, "author": "Zeki", "language": "tr-TR",
  "header": "Gizli — İç Kullanım",
  "footer": "Sayfa {page} / {pages}",
  "landscape": false,
  "blocks": [
    {"type": "heading", "level": 1, "text": "Giriş"},
    {"type": "paragraph", "align": "left",
     "text": ["Normal, ", {"text": "kalın", "bold": true}, ", ", {"text": "eğik", "italic": true},
              ", ", {"text": "bağlantı", "link": "https://example.com"}, ", ", {"text": "kod", "code": true}]},
    {"type": "list", "ordered": false, "items": ["Birinci", {"text": "İç madde", "level": 1}]},
    {"type": "list", "ordered": true,  "items": ["Bir", "İki"]},
    {"type": "table", "header": ["Ürün", "Adet"], "rows": [["Çay", "10"], ["Şeker", "4"]],
     "column_widths": [3, 1], "caption": "Tablo 1"},
    {"type": "image", "source": {"base64": "<png/jpeg>"} , "width_px": 320, "caption": "Şekil 1"},
    {"type": "code", "text": "fn main() {}"},
    {"type": "page_break"}
  ]
}
```

Text fields (`text`, table cells) are a string **or** a list of runs (`string | {text, bold, italic, underline, code, link, color}`).
`markdown: "# Başlık ..."` can be given instead of (or after) `blocks`.
Images: PNG / JPEG, `{"base64": ...}` (also `data:` URIs) or `{"path": "docs/logo.png"}` inside the project.

## WorkbookSpec (XLSX)

```json
{
  "title": "Satışlar",
  "sheets": [{
    "name": "Özet",
    "header": true,
    "rows": [
      ["Ürün", "Adet", "Fiyat", "Tutar", "Sipariş no"],
      ["Çay", 10, 12.5, "=B2*C2", "00123"],
      ["Şeker", 4, {"value": 20, "format": "#,##0.00"}, {"formula": "=B3*C3", "result": 80}, "12345678901234567890"],
      ["Toplam", "=SUM(B2:B3)", null, "=SUM(D2:D3)", {"value": "2026-12-21", "type": "date"}]
    ],
    "column_widths": [18, 8], "freeze_rows": 1, "autofilter": true, "merges": ["A6:C6"],
    "charts": [{"type": "column", "title": "Adet", "categories": "A2:A3",
                "series": [{"name": "Adet", "values": "B2:B3"}], "anchor": "H2",
                "x_axis_title": "Ürün", "y_axis_title": "Adet"}]
  }]
}
```

Cells: `null`, bool, number, string (stays text — leading zeros and 15+ digit ids survive — unless it starts with `=`,
then it is a formula) or an object `{value | text | formula, result, type: date|datetime, format, bold, italic, color, bg, align, wrap, border}`.
Sheet names are sanitised (31 chars, no `[]:*?/\`, unique case-insensitively). With `header: true` the first row is
styled and the pane frozen. Charts: `column | bar | line | pie | area | scatter`.

## PresentationSpec (PPTX)

```json
{
  "title": "Çeyrek Sunumu", "language": "tr-TR", "accent_color": "1F4E79",
  "slides": [
    {"layout": "title", "title": "Çeyrek Değerlendirmesi", "subtitle": "İstanbul", "notes": "Açılış."},
    {"layout": "section", "title": "Bölüm 1"},
    {"layout": "content", "title": "Öne çıkanlar",
     "bullets": ["Satışlar arttı", {"text": "İç madde", "level": 1}, {"text": "Vurgulu", "bold": true}],
     "image": {"base64": "..."}, "notes": "Konuşmacı notu"},
    {"layout": "two_column", "title": "Karşılaştırma",
     "left": {"heading": "Önce", "bullets": ["A"]}, "right": {"heading": "Sonra", "bullets": ["B"], "image": {"base64": "..."}}},
    {"layout": "image", "title": "Grafik", "image": {"base64": "..."}, "caption": "Şekil"},
    {"layout": "table", "title": "Tablo", "header": ["Bölge", "Satış"], "rows": [["Marmara", "100"]]}
  ]
}
```

The package has one master, five layouts, theme, notes master, notes slides, media and a content-types / rels graph that
the tests check (all XML well-formed, every relationship target exists, every part has a content type, unique shape ids).

## CalendarEventSpec (ICS) and EmailDraftSpec (EML)

```json
{"title": "Haftalık toplantı", "start": "2026-12-22T14:00:00+03:00", "duration_minutes": 45,
 "location": "Oda 3", "description": "Gündem...", "url": "https://teams.example.com/x",
 "attendees": [{"email": "ali@example.com", "name": "Ali"}], "organizer_email": "zeki@example.com",
 "reminder_minutes": 15, "rrule": "FREQ=WEEKLY;COUNT=4"}

{"from": "Zeki <zeki@example.com>", "to": ["ali@example.com"], "cc": [], "subject": "Özet",
 "body": "Merhaba...", "body_html": "<p>Merhaba</p>",
 "attachments": [{"filename": "rapor.pdf", "path": "artifacts/rapor.pdf"}]}
```

ICS: RFC 3339 times become UTC; local times (`2026-12-22T14:00`) are written floating (+ `X-WR-TIMEZONE` when
`timezone` is given); an `end` without offset after a `start` with one is read on the start's clock, while an `end` with
an offset after a floating `start` is rejected; `all_day` uses dates (`end` is the last day, inclusive); lines folded at 75 octets; `METHOD:REQUEST`
when there are attendees, else `PUBLISH`. EML: UTF-8 base64 bodies, RFC 2047 subjects/names, RFC 2231 file names,
header-injection (CR/LF) rejected, `X-Unsent: 1` so Outlook opens it as an editable draft. Nothing is ever sent.

## Fonts

PDFs embed subsets of **DejaVu Sans** (regular, bold, oblique, bold-oblique) from `assets/fonts/`, licensed under the
free Bitstream Vera / DejaVu license (`assets/fonts/DEJAVU-LICENSE.txt`, redistribution allowed). Text is written as
Type0 / Identity-H with a ToUnicode CMap, so Turkish `ğüşıöçİ` renders and copy / search / text extraction work.

## Limitations

- PDF: left-to-right scripts only (no Arabic / Hebrew shaping, no CJK — the font has no such glyphs, `?` is shown);
  no kerning / hyphenation; Latin-optimised line breaking; one font family; no embedded vector charts.
- DOCX: one section, A4; images PNG / JPEG only; no footnotes / TOC / comments; nested markdown lists inherit the
  top-level list's ordered/bullet kind; inline `code` is shaded only in DOCX.
- XLSX: formulas are written without cached values unless `result` is given (Excel recalculates on open; some viewers
  show 0 until then); conditional formats / data validation / pivot tables not exposed.
- PPTX: fixed 16:9 layouts with simple auto font sizing (estimate, not measured); no transitions, animations, charts or
  smart-art; verified structurally (XML + rels + content types) and by parsing, not in PowerPoint itself.
- ICS: no `VTIMEZONE` blocks — use RFC 3339 offsets for exact instants.
- Images from URLs are not fetched (no network); pass base64 or a project path.
