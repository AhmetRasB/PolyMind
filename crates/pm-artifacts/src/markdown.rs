//! Markdown -> `DocumentSpec` blocks (pulldown-cmark). Lets the model write Markdown and get
//! DOCX / PDF through the same renderers.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::spec::*;
use crate::{RenderOptions, Result};

/// If the spec carries `markdown`, append its blocks and return the merged spec.
pub fn resolve(spec: &DocumentSpec, _opts: &RenderOptions) -> Result<DocumentSpec> {
    let mut out = spec.clone();
    if let Some(md) = &spec.markdown {
        out.blocks.extend(markdown_to_blocks(md));
        out.markdown = None;
    }
    Ok(out)
}

/// Convert Markdown source to document blocks.
pub fn markdown_to_blocks(md: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut c = Conv::default();
    for ev in Parser::new_ext(md, opts) {
        c.event(ev);
    }
    c.finish()
}

#[derive(Default)]
struct Conv {
    blocks: Vec<Block>,
    runs: Vec<Run>,
    bold: u32,
    italic: u32,
    quote: u32,
    link: Vec<String>,
    heading: Option<u8>,
    // list state
    list_depth: usize,
    top_ordered: bool,
    items: Vec<ListItem>,
    // table state
    in_table: bool,
    in_head: bool,
    table: TableBlock,
    row: Vec<Inlines>,
    // code block
    code: Option<String>,
    // images
    image_dest: Option<String>,
    image_alt: String,
    pending_images: Vec<Block>,
    // a list item's paragraph ended: the next text in the same item starts on a new line
    item_para_break: bool,
}

impl Conv {
    fn push_text(&mut self, t: &str, code: bool) {
        if t.is_empty() {
            return;
        }
        if self.image_dest.is_some() {
            self.image_alt.push_str(t);
            return;
        }
        if std::mem::take(&mut self.item_para_break) && self.list_depth > 0 && self.runs.iter().any(|r| !r.text.trim().is_empty()) {
            self.runs.push(Run { text: "\n".into(), ..Default::default() });
        }
        self.runs.push(Run {
            text: t.to_string(),
            bold: self.bold > 0,
            italic: self.italic > 0 || self.quote > 0,
            code,
            link: self.link.last().cloned(),
            ..Default::default()
        });
    }

    fn take_inlines(&mut self) -> Inlines {
        let runs = std::mem::take(&mut self.runs);
        Inlines::Runs(runs.into_iter().map(Inline::Run).collect())
    }

    /// Images collected inside headings, list items, tables or quotes go after that block.
    fn flush_images(&mut self) {
        let imgs = std::mem::take(&mut self.pending_images);
        self.blocks.extend(imgs);
    }

    fn flush_item(&mut self) {
        self.item_para_break = false;
        if self.runs.iter().any(|r| !r.text.trim().is_empty()) {
            let text = self.take_inlines();
            self.items.push(ListItem::Item { text, level: (self.list_depth.saturating_sub(1)) as u8 });
        } else {
            self.runs.clear();
        }
    }

    fn flush_list(&mut self) {
        if !self.items.is_empty() {
            let items = std::mem::take(&mut self.items);
            self.blocks.push(Block::List { ordered: self.top_ordered, items });
        }
    }

    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    self.heading = Some(match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    })
                }
                Tag::Paragraph => {}
                Tag::BlockQuote(_) => self.quote += 1,
                Tag::CodeBlock(kind) => {
                    let _ = matches!(kind, CodeBlockKind::Fenced(_));
                    self.code = Some(String::new());
                }
                Tag::List(start) => {
                    if self.list_depth == 0 {
                        self.top_ordered = start.is_some();
                    } else {
                        self.flush_item();
                    }
                    self.list_depth += 1;
                }
                Tag::Item => {}
                Tag::Emphasis => self.italic += 1,
                Tag::Strong => self.bold += 1,
                Tag::Strikethrough => {}
                Tag::Link { dest_url, .. } => self.link.push(dest_url.to_string()),
                Tag::Image { dest_url, .. } => {
                    self.image_dest = Some(dest_url.to_string());
                    self.image_alt.clear();
                }
                Tag::Table(_) => {
                    self.in_table = true;
                    self.table = TableBlock::default();
                }
                Tag::TableHead => {
                    self.in_head = true;
                    self.row.clear();
                }
                Tag::TableRow => self.row.clear(),
                Tag::TableCell => self.runs.clear(),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    let level = self.heading.take().unwrap_or(1);
                    let text = self.take_inlines();
                    self.blocks.push(Block::Heading { level, text });
                    self.flush_images();
                }
                TagEnd::Paragraph => {
                    if self.list_depth == 0 && !self.in_table {
                        if self.runs.iter().any(|r| !r.text.is_empty()) {
                            let text = self.take_inlines();
                            self.blocks.push(Block::Paragraph { text, align: Align::Left });
                        } else {
                            self.runs.clear();
                        }
                        self.flush_images();
                    } else if self.list_depth > 0 {
                        self.item_para_break = true;
                    }
                }
                TagEnd::BlockQuote(_) => self.quote = self.quote.saturating_sub(1),
                TagEnd::CodeBlock => {
                    if let Some(c) = self.code.take() {
                        let text = c.trim_end_matches('\n').to_string();
                        if self.list_depth > 0 {
                            // A code block inside a list item ("1. Run:" + fenced block) stays in
                            // that item as code runs on their own lines: pushing a block here
                            // would print it above the whole list and split the numbering.
                            if self.runs.iter().any(|r| !r.text.trim().is_empty()) {
                                self.runs.push(Run { text: "\n".into(), ..Default::default() });
                            }
                            self.item_para_break = false;
                            self.runs.push(Run { text, code: true, ..Default::default() });
                            self.item_para_break = true;
                        } else {
                            self.blocks.push(Block::Code { text });
                        }
                    }
                }
                TagEnd::List(_) => {
                    self.flush_item();
                    self.list_depth = self.list_depth.saturating_sub(1);
                    if self.list_depth == 0 {
                        self.flush_list();
                        self.flush_images();
                    }
                }
                TagEnd::Item => self.flush_item(),
                TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
                TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
                TagEnd::Link => {
                    self.link.pop();
                }
                TagEnd::Image => {
                    if let Some(dest) = self.image_dest.take() {
                        let alt = std::mem::take(&mut self.image_alt);
                        let src = if dest.starts_with("data:") {
                            Some(ImageSource { base64: Some(dest.clone()), path: None })
                        } else if dest.starts_with("http://") || dest.starts_with("https://") {
                            None
                        } else {
                            Some(ImageSource { base64: None, path: Some(dest.clone()) })
                        };
                        match src {
                            Some(source) => self.pending_images.push(Block::Image(ImageBlock {
                                source,
                                width_px: None,
                                alt: Some(alt.clone()),
                                caption: if alt.is_empty() { None } else { Some(alt) },
                            })),
                            None => {
                                self.runs.push(Run {
                                    text: if alt.is_empty() { dest.clone() } else { alt },
                                    link: Some(dest),
                                    ..Default::default()
                                });
                            }
                        }
                    }
                }
                TagEnd::TableCell => {
                    let cell = self.take_inlines();
                    self.row.push(cell);
                }
                TagEnd::TableHead => {
                    self.table.header = std::mem::take(&mut self.row);
                    self.in_head = false;
                }
                TagEnd::TableRow => {
                    let r = std::mem::take(&mut self.row);
                    self.table.rows.push(r);
                }
                TagEnd::Table => {
                    self.in_table = false;
                    let t = std::mem::take(&mut self.table);
                    self.blocks.push(Block::Table(t));
                    self.flush_images();
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some(c) = self.code.as_mut() {
                    c.push_str(&t);
                } else {
                    self.push_text(&t, false);
                }
            }
            Event::Code(t) => self.push_text(&t, true),
            Event::SoftBreak => self.push_text(" ", false),
            Event::HardBreak => self.push_text("\n", false),
            Event::Rule => self.blocks.push(Block::Paragraph { text: "* * *".into(), align: Align::Center }),
            Event::TaskListMarker(done) => self.push_text(if done { "☑ " } else { "☐ " }, false),
            // `<br>` is common in model-written table cells; it is a line break, not markup to drop.
            Event::InlineHtml(h) if is_br(&h) => self.push_text("\n", false),
            Event::Html(_) | Event::InlineHtml(_) => {}
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<Block> {
        if self.runs.iter().any(|r| !r.text.is_empty()) {
            let text = self.take_inlines();
            self.blocks.push(Block::Paragraph { text, align: Align::Left });
        }
        self.flush_list();
        self.flush_images();
        self.blocks
    }
}

fn is_br(h: &str) -> bool {
    let t: String = h.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    matches!(t.as_str(), "<br>" | "<br/>" | "</br>")
}
