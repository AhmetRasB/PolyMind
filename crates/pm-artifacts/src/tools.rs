//! `pm_types::Tool` implementations: the model writes a JSON spec, Rust renders the file into the
//! configured output directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pm_types::{RiskLevel, Tool, ToolContext, ToolOutput, ToolRegistry, ToolSpec};
use serde::de::DeserializeOwned;

use crate::spec::*;
use crate::util::{sanitize_filename, write_unique};
use crate::{ArtifactError, RenderOptions, Rendered, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Document,
    Spreadsheet,
    Presentation,
    Pdf,
    Calendar,
    Email,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Document => "create_document",
            Kind::Spreadsheet => "create_spreadsheet",
            Kind::Presentation => "create_presentation",
            Kind::Pdf => "create_pdf",
            Kind::Calendar => "create_calendar_event",
            Kind::Email => "create_email_draft",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Kind::Document => "Create a Word document (.docx) from a structured spec: headings, paragraphs with bold / italic / links, bullet and numbered lists, tables, images, page breaks, header and footer (use {page} / {pages} in footer). Alternatively pass `markdown` instead of `blocks`. Turkish and other Unicode text is supported. Writes the file into the output folder and returns its path.",
            Kind::Spreadsheet => "Create an Excel workbook (.xlsx): multiple sheets, typed cells (numbers, text, bools, dates), formulas (strings starting with `=`), number formats, column widths, freeze panes, autofilter, merged ranges and charts (column, bar, line, pie, area, scatter). Strings stay text, so ids with leading zeros are preserved. Writes the file into the output folder and returns its path.",
            Kind::Presentation => "Create a PowerPoint presentation (.pptx): title, section, content (bullets with levels, optional image), two-column, image and table slides, each with optional speaker notes. Writes the file into the output folder and returns its path.",
            Kind::Pdf => "Create a PDF from the same document spec as create_document (headings, paragraphs, lists, tables, images, code, header / footer with page numbers) or from `markdown`. Embeds a Unicode font, so Turkish characters render correctly. Writes the file into the output folder and returns its path.",
            Kind::Calendar => "Create an iCalendar event file (.ics) that opens in Outlook / Teams / any calendar app, with attendees, location, online meeting link, reminder and optional recurrence. The event is not sent anywhere; the user imports or sends it.",
            Kind::Email => "Create an email draft file (.eml, opens as an unsent draft in Outlook / Thunderbird) with recipients, subject, plain and optional HTML body, and attachments. The email is not sent; the user reviews and sends it.",
        }
    }

    fn schema(self) -> serde_json::Value {
        let schema = match self {
            Kind::Document | Kind::Pdf => schemars::schema_for!(DocumentSpec),
            Kind::Spreadsheet => schemars::schema_for!(WorkbookSpec),
            Kind::Presentation => schemars::schema_for!(PresentationSpec),
            Kind::Calendar => schemars::schema_for!(CalendarEventSpec),
            Kind::Email => schemars::schema_for!(EmailDraftSpec),
        };
        serde_json::to_value(&schema).unwrap_or_else(|_| serde_json::json!({"type": "object"}))
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Document => "Word document",
            Kind::Spreadsheet => "Excel workbook",
            Kind::Presentation => "PowerPoint presentation",
            Kind::Pdf => "PDF",
            Kind::Calendar => "calendar event",
            Kind::Email => "email draft",
        }
    }
}

/// Registry of the six artifact tools writing into `output_dir`.
#[derive(Clone)]
pub struct ArtifactTools {
    tools: Vec<Arc<dyn Tool>>,
}

impl ToolRegistry for ArtifactTools {
    fn list(&self) -> Vec<Arc<dyn Tool>> {
        self.tools.clone()
    }
}

impl ArtifactTools {
    pub fn new(output_dir: impl Into<PathBuf>) -> Self {
        artifact_tools(output_dir)
    }
    pub fn into_vec(self) -> Vec<Arc<dyn Tool>> {
        self.tools
    }
}

/// Build the artifact tools. A relative `output_dir` is resolved against the session `cwd`
/// at call time. Files are only ever written directly inside this directory.
pub fn artifact_tools(output_dir: impl Into<PathBuf>) -> ArtifactTools {
    let dir: PathBuf = output_dir.into();
    let tools = [Kind::Document, Kind::Spreadsheet, Kind::Presentation, Kind::Pdf, Kind::Calendar, Kind::Email]
        .into_iter()
        .map(|kind| Arc::new(ArtifactTool { kind, output_dir: dir.clone() }) as Arc<dyn Tool>)
        .collect();
    ArtifactTools { tools }
}

struct ArtifactTool {
    kind: Kind,
    output_dir: PathBuf,
}

impl ArtifactTool {
    fn resolve_dir(&self, cwd: &Path) -> PathBuf {
        if self.output_dir.is_absolute() {
            self.output_dir.clone()
        } else {
            cwd.join(&self.output_dir)
        }
    }
}

/// Canonicalise the nearest existing ancestor so symlinks / `..` cannot fake "inside".
fn best_canonical(p: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(c) = cur.canonicalize() {
            let mut out = c;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return out;
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent().map(|p| p.to_path_buf())) {
            (Some(n), Some(parent)) => {
                tail.push(n);
                cur = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

fn is_inside(root: &Path, target: &Path) -> bool {
    best_canonical(target).starts_with(best_canonical(root))
}

fn render(kind: Kind, input: serde_json::Value, opts: RenderOptions) -> Result<(Rendered, Option<String>, String)> {
    // returns (rendered, filename hint, title fallback)
    match kind {
        Kind::Document => {
            let s: DocumentSpec = from_value(input)?;
            check_doc(&s)?;
            let r = crate::docx::render_docx(&s, &opts)?;
            Ok((r, s.filename.clone(), s.title.clone()))
        }
        Kind::Pdf => {
            let s: DocumentSpec = from_value(input)?;
            check_doc(&s)?;
            let r = crate::pdf::render_pdf(&s, &opts)?;
            Ok((r, s.filename.clone(), s.title.clone()))
        }
        Kind::Spreadsheet => {
            let s: WorkbookSpec = from_value(input)?;
            let r = crate::xlsx::render_xlsx(&s, &opts)?;
            Ok((r, s.filename.clone(), s.title.clone().unwrap_or_else(|| "workbook".into())))
        }
        Kind::Presentation => {
            let s: PresentationSpec = from_value(input)?;
            let r = crate::pptx::render_pptx(&s, &opts)?;
            Ok((r, s.filename.clone(), s.title.clone()))
        }
        Kind::Calendar => {
            let s: CalendarEventSpec = from_value(input)?;
            let r = crate::ics::render_ics(&s)?;
            Ok((r, s.filename.clone(), s.title.clone()))
        }
        Kind::Email => {
            let s: EmailDraftSpec = from_value(input)?;
            let r = crate::eml::render_eml(&s, &opts)?;
            Ok((r, s.filename.clone(), s.subject.clone()))
        }
    }
}

fn from_value<T: DeserializeOwned>(v: serde_json::Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| ArtifactError::Invalid(e.to_string()))
}

fn check_doc(s: &DocumentSpec) -> Result<()> {
    if s.blocks.is_empty() && s.markdown.as_deref().map(|m| m.trim().is_empty()).unwrap_or(true) && !s.show_title {
        return Err(ArtifactError::Invalid("document is empty: provide `blocks` or `markdown`".into()));
    }
    Ok(())
}

#[async_trait::async_trait]
impl Tool for ArtifactTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.kind.name().to_string(),
            description: self.kind.description().to_string(),
            input_schema: self.kind.schema(),
        }
    }

    fn risk(&self, _input: &serde_json::Value, cwd: &Path) -> RiskLevel {
        if is_inside(cwd, &self.resolve_dir(cwd)) {
            RiskLevel::Write
        } else {
            RiskLevel::WriteExternal
        }
    }

    fn summarize(&self, input: &serde_json::Value) -> String {
        let title = input
            .get("title")
            .or_else(|| input.get("subject"))
            .and_then(|v| v.as_str())
            .or_else(|| input.get("filename").and_then(|v| v.as_str()))
            .unwrap_or("");
        let dir = self.output_dir.display();
        if title.is_empty() {
            format!("Create {} in {dir}", self.kind.label())
        } else {
            format!("Create {} \"{}\" in {dir}", self.kind.label(), title)
        }
    }

    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if ctx.read_only {
            return ToolOutput::err(format!("{} is disabled in plan (read-only) mode.", self.kind.name()));
        }
        if ctx.cancel.is_cancelled() {
            return ToolOutput::err("Cancelled.");
        }
        // Early structural validation gives the model a precise message.
        if !input.is_object() {
            return ToolOutput::err("Invalid input: expected a JSON object.");
        }

        let dir = self.resolve_dir(&ctx.cwd);
        let kind = self.kind;
        let cwd = ctx.cwd.clone();
        let cancel = ctx.cancel.clone();
        let fut = tokio::task::spawn_blocking(move || -> Result<(PathBuf, Rendered)> {
            let opts = RenderOptions::with_base(&cwd);
            let (rendered, hint, title) = render(kind, input, opts)?;
            // The caller stops waiting on cancel, but this blocking task runs on: do not leave a
            // file behind for a call that was reported as cancelled.
            if cancel.is_cancelled() {
                return Err(ArtifactError::Render("cancelled".into()));
            }
            std::fs::create_dir_all(&dir).map_err(|e| ArtifactError::Io(format!("{}: {e}", dir.display())))?;
            let fallback = if title.trim().is_empty() { kind.label().to_string() } else { title };
            let name = sanitize_filename(hint.as_deref().unwrap_or(&fallback), &fallback, rendered.ext);
            let path = write_unique(&dir, &name, &rendered.bytes)?;
            // Cancelled while the file was being written: the caller already reported
            // "Cancelled.", so take the file back out instead of leaving an orphan.
            if cancel.is_cancelled() {
                let _ = std::fs::remove_file(&path);
                return Err(ArtifactError::Render("cancelled".into()));
            }
            Ok((path, rendered))
        });
        // `biased`: a render that already finished (file on disk) is reported as created even if
        // the cancel lands in the same instant, so the reply always matches the disk.
        let res = tokio::select! {
            biased;
            r = fut => r,
            _ = ctx.cancel.cancelled() => return ToolOutput::err("Cancelled."),
        };
        match res {
            Ok(Ok((path, r))) => {
                let p = path.display().to_string();
                ToolOutput::ok(format!("Created {p}\n{}", r.summary)).with_meta(serde_json::json!({
                    "path": p,
                    "bytes": r.bytes.len(),
                    "format": r.ext,
                    "summary": r.summary,
                    "kind": "artifact",
                }))
            }
            Ok(Err(e)) => ToolOutput::err(e.to_string()),
            Err(e) => ToolOutput::err(format!("render task failed: {e}")),
        }
    }
}

/// Convenience for tests / callers without the tool layer.
pub fn write_rendered(dir: &Path, name_hint: &str, r: &Rendered) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).map_err(|e| ArtifactError::Io(e.to_string()))?;
    write_unique(dir, &sanitize_filename(name_hint, "artifact", r.ext), &r.bytes)
}
