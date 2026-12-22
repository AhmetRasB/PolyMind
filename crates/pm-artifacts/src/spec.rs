//! Structured specs the model writes; Rust renders them. Every type derives
//! `JsonSchema` so the schemas can be handed to the model as tool input schemas.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------- shared text

/// Inline text: a plain string or a list of styled runs.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum Inlines {
    Text(String),
    Runs(Vec<Inline>),
}

impl Default for Inlines {
    fn default() -> Self {
        Inlines::Text(String::new())
    }
}

/// One inline element: a plain string, or an object with styling / link.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum Inline {
    Text(String),
    Run(Run),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub text: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    /// Monospace-looking inline code (shaded in DOCX, plain in PDF).
    #[serde(default)]
    pub code: bool,
    /// Hyperlink target (http/https/mailto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Text colour as hex `RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl Inlines {
    /// Flatten into styled runs.
    pub fn runs(&self) -> Vec<Run> {
        match self {
            Inlines::Text(t) => vec![Run { text: t.clone(), ..Default::default() }],
            Inlines::Runs(v) => v
                .iter()
                .map(|i| match i {
                    Inline::Text(t) => Run { text: t.clone(), ..Default::default() },
                    Inline::Run(r) => r.clone(),
                })
                .collect(),
        }
    }
    pub fn plain(&self) -> String {
        self.runs().iter().map(|r| r.text.as_str()).collect()
    }
}

impl From<&str> for Inlines {
    fn from(s: &str) -> Self {
        Inlines::Text(s.to_string())
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// Where an image comes from: `base64` (raw or a `data:` URI) or `path`. If both are given, `base64` wins.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ImageSource {
    /// Base64 (or `data:image/png;base64,...`) PNG / JPEG bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
    /// File path (PNG / JPEG) relative to the project directory; must stay inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

// ------------------------------------------------------------------ document

/// Document spec used for DOCX and PDF. Provide `blocks`, or `markdown`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DocumentSpec {
    /// Output file name (without directory). Extension is added automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// Document title (metadata; also rendered as a Title paragraph when `show_title` is true).
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub show_title: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// BCP-47 language tag, e.g. `tr-TR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Running header text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Running footer text. The tokens `{page}` and `{pages}` are replaced by page numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    /// Page orientation: portrait (default) or landscape.
    #[serde(default)]
    pub landscape: bool,
    /// Content blocks in order.
    #[serde(default)]
    pub blocks: Vec<Block>,
    /// Alternative to `blocks`: Markdown source (headings, emphasis, lists, tables, code, links, images).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    /// Heading level 1-6.
    Heading { level: u8, text: Inlines },
    Paragraph {
        text: Inlines,
        #[serde(default)]
        align: Align,
    },
    /// Bullet or numbered list; items may be nested via `level` (0-based).
    List {
        #[serde(default)]
        ordered: bool,
        items: Vec<ListItem>,
    },
    Table(TableBlock),
    Image(ImageBlock),
    /// Preformatted code (monospace-like, shaded).
    Code { text: String },
    PageBreak,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum ListItem {
    Text(String),
    Item {
        text: Inlines,
        #[serde(default)]
        level: u8,
    },
}

impl ListItem {
    pub fn parts(&self) -> (Inlines, u8) {
        match self {
            ListItem::Text(t) => (Inlines::Text(t.clone()), 0),
            ListItem::Item { text, level } => (text.clone(), (*level).min(5)),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TableBlock {
    /// Header row (rendered bold with shading). Optional.
    #[serde(default)]
    pub header: Vec<Inlines>,
    pub rows: Vec<Vec<Inlines>>,
    /// Relative column widths (any positive numbers). Default: auto-fit by content.
    #[serde(default)]
    pub column_widths: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ImageBlock {
    pub source: ImageSource,
    /// Display width in pixels at 96 dpi (default: natural size, capped to the page width).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

// --------------------------------------------------------------- spreadsheet

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkbookSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub sheets: Vec<SheetSpec>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SheetSpec {
    /// Sheet name (max 31 chars; invalid characters are replaced automatically).
    pub name: String,
    /// Row-major cells starting at A1. A cell is null, bool, number, string, or a cell object.
    /// Strings stay text (leading zeros / long ids are preserved) except strings starting with `=`,
    /// which are formulas. Use `{"text": "=literal"}` to force text.
    #[serde(default)]
    pub rows: Vec<Vec<Cell>>,
    /// Treat the first row as a header (bold, shaded, bordered). Default true.
    #[serde(default = "yes")]
    pub header: bool,
    /// Column widths in characters, by column index. Missing columns auto-fit to content.
    #[serde(default)]
    pub column_widths: Vec<f64>,
    /// Number of top rows to freeze.
    #[serde(default)]
    pub freeze_rows: u32,
    /// Number of left columns to freeze.
    #[serde(default)]
    pub freeze_cols: u32,
    /// Add an autofilter on the header row.
    #[serde(default)]
    pub autofilter: bool,
    /// Merged ranges like `A1:C1`.
    #[serde(default)]
    pub merges: Vec<String>,
    #[serde(default)]
    pub charts: Vec<ChartSpec>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum Cell {
    Null(()),
    Bool(bool),
    Number(f64),
    Text(String),
    Object(CellObject),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CellObject {
    /// Value: number, string, bool or null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    /// Literal text (never interpreted as formula / number).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Formula, e.g. `=SUM(B2:B10)` (leading `=` optional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    /// Cached formula result shown by viewers that do not recalculate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<f64>,
    /// `date` / `datetime`: `value` is an ISO string (`2026-12-21` / `2026-12-21T09:30:00`).
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<CellKind>,
    /// Excel number format, e.g. `#,##0.00`, `0%`, `dd.mm.yyyy`, `#,##0 "TL"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    /// Font colour `RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Background `RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(default)]
    pub wrap: bool,
    #[serde(default)]
    pub border: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CellKind {
    Date,
    Datetime,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Column,
    Bar,
    Line,
    Pie,
    Area,
    Scatter,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChartSpec {
    #[serde(default, rename = "type")]
    pub kind: ChartKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Category labels range on this sheet, e.g. `A2:A13`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<String>,
    pub series: Vec<ChartSeries>,
    /// Top-left anchor cell, e.g. `F2`.
    #[serde(default = "default_anchor")]
    pub anchor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_axis_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y_axis_title: Option<String>,
}

fn default_anchor() -> String {
    "H2".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChartSeries {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Values range on this sheet, e.g. `B2:B13`.
    pub values: String,
}

// ------------------------------------------------------------- presentation

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PresentationSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// BCP-47 language tag, e.g. `tr-TR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Accent colour `RRGGBB` (default 1F4E79).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    pub slides: Vec<SlideSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(tag = "layout", rename_all = "snake_case")]
pub enum SlideSpec {
    /// Title slide.
    Title {
        title: String,
        #[serde(default)]
        subtitle: Option<String>,
        #[serde(default)]
        notes: Option<String>,
    },
    /// Section divider.
    Section {
        title: String,
        #[serde(default)]
        subtitle: Option<String>,
        #[serde(default)]
        notes: Option<String>,
    },
    /// Title + bullet list (optionally with an image on the right).
    Content {
        title: String,
        #[serde(default)]
        bullets: Vec<Bullet>,
        #[serde(default)]
        image: Option<ImageSource>,
        #[serde(default)]
        notes: Option<String>,
    },
    /// Two columns, each with optional heading, bullets and image.
    TwoColumn {
        title: String,
        left: Column,
        right: Column,
        #[serde(default)]
        notes: Option<String>,
    },
    /// Full image with optional caption.
    Image {
        title: Option<String>,
        image: ImageSource,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        notes: Option<String>,
    },
    /// Title + table.
    Table {
        title: String,
        header: Vec<String>,
        rows: Vec<Vec<String>>,
        #[serde(default)]
        notes: Option<String>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Column {
    #[serde(default)]
    pub heading: Option<String>,
    #[serde(default)]
    pub bullets: Vec<Bullet>,
    #[serde(default)]
    pub image: Option<ImageSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum Bullet {
    Text(String),
    Item {
        text: String,
        /// Indent level 0-4.
        #[serde(default)]
        level: u8,
        #[serde(default)]
        bold: bool,
    },
}

impl Bullet {
    pub fn parts(&self) -> (&str, u8, bool) {
        match self {
            Bullet::Text(t) => (t, 0, false),
            Bullet::Item { text, level, bold } => (text, (*level).min(4), *bold),
        }
    }
}

// -------------------------------------------------------------- calendar/email

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Attendee {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Optional attendee instead of required.
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CalendarEventSpec {
    #[serde(default)]
    pub filename: Option<String>,
    pub title: String,
    /// RFC 3339 (`2026-12-22T14:00:00+03:00`, `...Z`) or local `2026-12-22T14:00` (floating / `timezone`).
    /// With `all_day`, a date `2026-12-22`.
    pub start: String,
    /// Same format as `start`. Default: start + `duration_minutes` (60).
    #[serde(default)]
    pub end: Option<String>,
    #[serde(default)]
    pub duration_minutes: Option<u32>,
    #[serde(default)]
    pub all_day: bool,
    /// IANA zone label (e.g. `Europe/Istanbul`) attached to local times as `X-WR-TIMEZONE`.
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub attendees: Vec<Attendee>,
    #[serde(default)]
    pub organizer_email: Option<String>,
    #[serde(default)]
    pub organizer_name: Option<String>,
    /// Online meeting URL (added to the description and `URL`).
    #[serde(default)]
    pub url: Option<String>,
    /// Minutes before start for a display reminder.
    #[serde(default)]
    pub reminder_minutes: Option<u32>,
    /// iCalendar recurrence rule without the `RRULE:` prefix, e.g. `FREQ=WEEKLY;COUNT=4`.
    #[serde(default)]
    pub rrule: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EmailAttachment {
    pub filename: String,
    /// Base64 content. Or `path` to a file inside the project directory.
    #[serde(default)]
    pub base64: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
}

/// An unsent email draft (`.eml` with `X-Unsent: 1`, opens as a draft in Outlook / Thunderbird).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EmailDraftSpec {
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    #[serde(default)]
    pub bcc: Vec<String>,
    pub subject: String,
    /// Plain-text body.
    #[serde(default)]
    pub body: String,
    /// Optional HTML body (sent as multipart/alternative).
    #[serde(default)]
    pub body_html: Option<String>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub attachments: Vec<EmailAttachment>,
}
