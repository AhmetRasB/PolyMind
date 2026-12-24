//! Polymind "meetings" screens: RPC adapter between the OpenClaw-protocol UI and the Polymind backend.
//! Owned by one feature; other code only calls `dispatch` / `METHODS` from `methods/mod.rs`.
//!
//! A meeting is a record (title, date, participants, optional project) with a transcript (typed, pasted, imported
//! from a .txt/.md/.vtt/.srt file, or produced by the media studio's transcription models from an audio/video file),
//! notes, and an AI summary (overview, decisions, action items, risks) written by the user's own models through the
//! model router. Records live in the store's key-value area under `meetings/m/<id>`; audio files are copied to
//! `<data dir>/meetings/<id>/`.
//!
//! Two method families:
//! - `polymind.meetings.*`: the full feature (create, edit, delete, transcribe, summarize, export, send to chat).
//! - `transcripts.*`: the upstream archive protocol (`list`, `get`, `summarize`, `export`, `status`), a read view
//!   over the same records, so the upstream schema-validated callers keep working.

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use futures::StreamExt;
use pm_types::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::{now, p_bool, p_str, p_u64, RpcError, RpcResult};

mod detect;
mod jobs;
mod rec;
mod sources;
mod stt;

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &[
    "polymind.meetings.record.devices",
    "polymind.meetings.record.permission",
    "polymind.meetings.record.requestPermission",
    "polymind.meetings.record.consent",
    "polymind.meetings.record.openSettings",
    "polymind.meetings.record.settings",
    "polymind.meetings.record.setSettings",
    "polymind.meetings.record.start",
    "polymind.meetings.record.stop",
    "polymind.meetings.record.pause",
    "polymind.meetings.record.resume",
    "polymind.meetings.record.status",
    "polymind.meetings.record.detect",
    "polymind.meetings.record.dismissDetected",
    "polymind.meetings.record.simulateDetected",
    "polymind.meetings.capabilities",
    "polymind.meetings.list",
    "polymind.meetings.get",
    "polymind.meetings.create",
    "polymind.meetings.update",
    "polymind.meetings.delete",
    "polymind.meetings.transcribe",
    "polymind.meetings.cancelTranscription",
    "polymind.meetings.summarize",
    "polymind.meetings.cancelSummary",
    "polymind.meetings.jobs",
    "polymind.meetings.export",
    "polymind.meetings.sendActionItems",
    "transcripts.list",
    "transcripts.get",
    "transcripts.summarize",
    "transcripts.export",
    "transcripts.status",
];

const KV_PREFIX: &str = "meetings/m/";
const PROVIDER_ID: &str = "polymind-meetings";
/// The largest file `transcribe` takes as `audioBase64`: what still fits in one WebSocket frame once base64-encoded,
/// with room for the rest of the request. A bigger frame closes the connection before this method sees it (S2-80);
/// bigger files are picked by path.
pub(crate) const MAX_UPLOAD_BYTES: usize = (crate::conn::MAX_PAYLOAD - 65_536) * 3 / 4;
const MAX_TRANSCRIPT_CHARS: usize = 2_000_000;
/// Transcripts longer than this are summarized in pieces first (small models have small context windows).
const CHUNK_CHARS: usize = 14_000;
const MAX_CHUNKS: usize = 24;
const SUMMARY_TIMEOUT_SECS: u64 = 180;

// ------------------------------------------------------------------ data model

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Segment {
    pub seq: u32,
    /// Offset from the start of the meeting, when the transcript carried timestamps.
    pub start_ms: Option<u64>,
    /// Only set when the transcript names speakers (the timeline works without them).
    pub speaker: Option<String>,
    pub text: String,
    /// The audio this line was heard in ([`AudioRef::id`]); none for typed or pasted lines. A heard line keeps it
    /// when the user corrects it (see `sources::keep_sources`). Transcribing that audio again replaces these lines only. Stays on the server (see `full_view`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ActionItem {
    pub id: String,
    pub text: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub done: bool,
    /// "ai" for items the summary model wrote, "user" for items added by hand. Old data has none (read as "ai").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ActionItem {
    pub fn is_user(&self) -> bool {
        self.source.as_deref() == Some("user")
    }
}

/// A regenerated summary replaces the AI action items only: items the user added by hand are kept (unless the new
/// summary has the same text, then the new one wins) and the done state of an item that comes back is carried over.
pub fn merge_regenerated_items(old: &[ActionItem], mut new: Vec<ActionItem>) -> Vec<ActionItem> {
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    for a in new.iter_mut() {
        if let Some(o) = old.iter().find(|o| same(&o.text, &a.text)) {
            a.done = o.done;
        }
    }
    for o in old.iter().filter(|o| o.is_user()) {
        if !new.iter().any(|a| same(&a.text, &o.text)) {
            new.push(o.clone());
        }
    }
    new
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Summary {
    pub overview: String,
    pub decisions: Vec<String>,
    pub action_items: Vec<ActionItem>,
    pub risks: Vec<String>,
    pub model: Option<String>,
    /// "model" or "heuristic" (the model answered, but not in the requested shape).
    pub source: String,
    pub generated_at: i64,
    pub language: Option<String>,
    /// The overview, decisions or risks were changed by hand after the model wrote them.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioRef {
    /// Names this audio inside the meeting: its folder (`rec-...` for a recording, `up-...` for an added file).
    /// Empty in records saved before the field existed.
    pub id: String,
    pub path: String,
    pub name: String,
    pub size: u64,
    /// Where a recording starts on the meeting's timeline (a second recording follows the first).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_ms: Option<u64>,
}

impl AudioRef {
    fn key(&self) -> &str {
        if self.id.is_empty() {
            &self.path
        } else {
            &self.id
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct JobRef {
    pub job_ids: Vec<String>,
    pub models: Vec<String>,
    pub started_at: i64,
    /// The audio being transcribed ([`AudioRef::id`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_id: Option<String>,
    /// The text replaces the whole transcript (a file the user added). Otherwise only the lines of that audio.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub replace_all: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    /// Start of the meeting, ms since the epoch.
    pub date: i64,
    pub participants: Vec<String>,
    pub project_id: Option<String>,
    /// Calendar event this meeting was created from (set by the calendar feature).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calendar_event_id: Option<String>,
    pub notes: String,
    /// "manual" | "transcript" | "audio"
    pub source: String,
    /// "empty" | "transcribing" | "ready" | "failed"
    pub status: String,
    pub error: Option<String>,
    /// Stable code for `error` (`TRANSCRIPTION_LOST`, `NO_SPEECH`, ...), so the page can say it in the user's
    /// language; `error` stays the English text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub segments: Vec<Segment>,
    /// The newest audio.
    pub audio: Option<AudioRef>,
    /// Every audio file kept for this meeting, oldest first (`audio` included).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recordings: Vec<AudioRef>,
    /// Timeline offset of the recording that runs now, so crash recovery knows where its audio belongs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rec_offset_ms: Option<u64>,
    pub job: Option<JobRef>,
    pub summary: Option<Summary>,
    /// When the transcript last changed (pasted, edited, transcribed, recorded). A summary written before that is
    /// stale and the page says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_updated_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Meeting {
    fn set_error(&mut self, code: &str, message: impl Into<String>) {
        self.error = Some(message.into());
        self.error_code = Some(code.to_string());
    }

    fn clear_error(&mut self) {
        self.error = None;
        self.error_code = None;
    }

    /// Make `audio` the meeting's newest audio; the earlier ones stay in `recordings`.
    fn add_audio(&mut self, audio: AudioRef) {
        if let Some(prev) = self.audio.take() {
            if !self.recordings.iter().any(|a| a.key() == prev.key()) {
                self.recordings.push(prev);
            }
        }
        self.recordings.retain(|a| a.key() != audio.key());
        self.recordings.push(audio.clone());
        self.audio = Some(audio);
    }

    /// Put the lines heard in audio `id` into the transcript: they take the place of the lines that came from the
    /// same audio before. Everything else (earlier recordings, typed lines) stays.
    fn put_heard(&mut self, id: &str, offset_ms: Option<u64>, mut heard: Vec<Segment>) {
        let from_here = |s: &Segment| s.src.as_deref() == Some(id);
        let at = (self.segments.iter().position(from_here))
            // nothing of it yet: before the first line of a later recording, else at the end
            .or_else(|| offset_ms.and_then(|o| self.segments.iter().position(|s| s.start_ms.is_some_and(|t| t > o))))
            .unwrap_or(self.segments.len());
        for s in heard.iter_mut() {
            s.src = Some(id.to_string());
        }
        let mut all = std::mem::take(&mut self.segments);
        let mut rest = all.split_off(at);
        rest.retain(|s| !from_here(s));
        all.extend(heard);
        all.extend(rest);
        for (i, s) in all.iter_mut().enumerate() {
            s.seq = i as u32;
        }
        self.segments = all;
    }
}

/// Tell every window that a meeting was created, changed or deleted (`updatedAt` lets the window that made the change
/// skip its own).
fn changed(ctx: &UiCtx, m: &Meeting, reason: &str) {
    ctx.emit_event(rec::EVENT, json!({ "kind": "changed", "meetingId": m.id, "reason": reason, "updatedAt": m.updated_at, "ts": now() }));
}

/// Text for one line (a title, a participant): without line breaks and without the characters the shared name rule
/// refuses. Empty when nothing one can see is left.
pub(crate) fn clean_line(s: &str) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = pm_remote_proto::names::clean_name(&one_line, usize::MAX).unwrap_or_default();
    // a dropped character between two spaces leaves both
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text for searching: case and accents do not matter, and the Turkish i letters are one letter ("iş" finds "İŞ").
fn folded(s: &str) -> String {
    super::sessions::fold_with(s, true).0
}

/// A language code from the page ("tr", "pt-BR"); English when it is missing or not a code.
fn language_param(p: &Value, key: &str) -> String {
    let ok = |l: &str| l.len() <= 16 && l.split(['-', '_']).next().is_some_and(|b| (2..=3).contains(&b.len())) && l.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    p_str(p, key).filter(|l| ok(l)).unwrap_or("en").to_string()
}

fn kv_key(id: &str) -> String {
    format!("{KV_PREFIX}{id}")
}

async fn load(ctx: &UiCtx, id: &str) -> Result<Meeting, RpcError> {
    let v = ctx.deps.store.kv_get(&kv_key(id)).await?.ok_or_else(|| RpcError::invalid("meeting not found").with_detail_code("MEETING_NOT_FOUND"))?;
    serde_json::from_value(v).map_err(|e| RpcError::invalid(format!("meeting record is damaged: {e}")).with_detail_code("MEETING_DAMAGED"))
}

async fn save(ctx: &UiCtx, m: &Meeting) -> Result<(), RpcError> {
    ctx.deps.store.kv_set(&kv_key(&m.id), &serde_json::to_value(m)?).await?;
    Ok(())
}

async fn load_all(ctx: &UiCtx) -> Vec<Meeting> {
    let rows = ctx.deps.store.kv_list(KV_PREFIX).await.unwrap_or_default();
    rows.into_iter().filter_map(|(_, v)| serde_json::from_value::<Meeting>(v).ok()).collect()
}

fn need<'a>(p: &'a Value, k: &str) -> Result<&'a str, RpcError> {
    p_str(p, k).filter(|s| !s.trim().is_empty()).ok_or_else(|| RpcError::invalid(format!("{k} is required")))
}

fn clean_list(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if let Some(a) = v.as_array() {
        for x in a {
            if let Some(s) = x.as_str() {
                let s = clean_line(s);
                if !s.is_empty() && s.chars().count() <= 120 && !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out.truncate(100);
    out
}

fn meetings_dir(ctx: &UiCtx) -> PathBuf {
    ctx.cfg.data_dir.clone().unwrap_or_else(|| std::env::temp_dir().join("polymind")).join("meetings")
}

// ------------------------------------------------------------------ transcript parsing

/// `mm:ss`, `h:mm:ss` or `hh:mm:ss[.mmm]` (comma or dot) -> ms.
fn parse_clock(s: &str) -> Option<u64> {
    let s = s.trim().replace(',', ".");
    let (main, frac) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (s.clone(), String::new()),
    };
    let parts: Vec<&str> = main.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.len() > 3 || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    // Only digits after the dot: anything else is not a clock (and slicing a multi-byte letter would panic).
    if !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let nums: Vec<u64> = parts.iter().map(|p| p.parse::<u64>().unwrap_or(0)).collect();
    let secs = if nums.len() == 3 { nums[0] * 3600 + nums[1] * 60 + nums[2] } else { nums[0] * 60 + nums[1] };
    let ms = if frac.is_empty() { 0 } else { format!("{:0<3}", &frac[..frac.len().min(3)]).parse::<u64>().unwrap_or(0) };
    Some(secs * 1000 + ms)
}

/// Strips a leading `[00:12]`, `(00:12)` or `00:12` timestamp.
fn split_timestamp(line: &str) -> (Option<u64>, &str) {
    let t = line.trim_start();
    let (open, rest) = match t.chars().next() {
        Some('[') => (Some(']'), &t[1..]),
        Some('(') => (Some(')'), &t[1..]),
        _ => (None, t),
    };
    let end = match open {
        Some(c) => rest.find(c),
        None => rest.find(|c: char| c.is_whitespace()),
    };
    if let Some(e) = end {
        if let Some(ms) = parse_clock(&rest[..e]) {
            let after = &rest[e + if open.is_some() { 1 } else { 0 }..];
            return (Some(ms), after.trim_start_matches(|c: char| c.is_whitespace() || c == '-' || c == '\u{2013}'));
        }
    }
    (None, line.trim())
}

/// Words that start a labelled line ("Decision: ...", "Karar: ...") rather than name who spoke.
const LINE_LABELS: &[&str] = &[
    "action", "action item", "action items", "agenda", "answer", "decision", "decisions", "next steps", "note", "notes", "question", "risk", "risks", "summary", "todo", "to do", "to-do", "update", "topic", "result", "outcome", "conclusion",
    "eylem", "gündem", "görev", "karar", "kararlar", "not", "notlar", "özet", "risk", "riskler", "soru", "cevap", "yanıt", "sonuç", "konu", "yapılacak", "yapılacaklar",
];

/// True when a word written in a script with capitals starts with a lower-case letter ("paragraph", "item"). Scripts
/// without capitals (Arabic, CJK, ...) never count as lower case.
fn starts_lower(word: &str) -> bool {
    word.chars().next().is_some_and(|c| c.is_lowercase())
}

/// "Name: text" when `Name` looks like a person (short, no sentence punctuation, not a label such as "Decision", and
/// a name of several words is written with capitals: "Second paragraph: ..." is a sentence, not a speaker).
fn split_speaker(line: &str) -> (Option<String>, &str) {
    if let Some((name, rest)) = line.split_once(':') {
        let n = name.trim();
        let words: Vec<&str> = n.split_whitespace().collect();
        let label = LINE_LABELS.contains(&n.to_lowercase().as_str());
        if !n.is_empty()
            && n.chars().count() <= 40
            && (1..=4).contains(&words.len())
            && !label
            && !(words.len() > 1 && words.iter().skip(1).any(|w| starts_lower(w) && !matches!(*w, "de" | "da" | "van" | "von" | "bin" | "al" | "la" | "le" | "di" | "du")))
            && !(words.len() > 1 && starts_lower(words[0]))
            && !n.chars().any(|c| matches!(c, '.' | '?' | '!' | ',' | ';' | '/' | '\\' | '"' | '(' | ')') || c.is_ascii_digit())
            && !rest.trim().is_empty()
            && !rest.trim_start().starts_with("//")
        {
            return (Some(n.to_string()), rest.trim());
        }
    }
    (None, line.trim())
}

/// Splits a long block of text into sentence-aligned chunks of at most `max` characters.
fn chunk_sentences(text: &str, max: usize) -> Vec<String> {
    // Character counts are tracked alongside the strings: counting them again for every character made a long
    // transcript without sentence punctuation quadratic (minutes of CPU for a 2 MB paste).
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let mut cur_n = 0usize;
    let mut sentence = String::new();
    let mut sentence_n = 0usize;
    let flush_sentence = |sentence: &mut String, sentence_n: &mut usize, cur: &mut String, cur_n: &mut usize, out: &mut Vec<String>| {
        let s = sentence.trim();
        if s.is_empty() {
            sentence.clear();
            *sentence_n = 0;
            return;
        }
        let s_n = s.chars().count();
        if !cur.is_empty() && *cur_n + 1 + s_n > max {
            out.push(std::mem::take(cur));
            *cur_n = 0;
        }
        if !cur.is_empty() {
            cur.push(' ');
            *cur_n += 1;
        }
        cur.push_str(s);
        *cur_n += s_n;
        sentence.clear();
        *sentence_n = 0;
    };
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        sentence.push(*c);
        sentence_n += 1;
        let end = matches!(c, '.' | '!' | '?' | '\u{2026}') && chars.get(i + 1).map(|n| n.is_whitespace()).unwrap_or(true);
        if end || sentence_n >= max {
            flush_sentence(&mut sentence, &mut sentence_n, &mut cur, &mut cur_n, &mut out);
        }
    }
    flush_sentence(&mut sentence, &mut sentence_n, &mut cur, &mut cur_n, &mut out);
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Turns pasted/uploaded transcript text into timeline segments. Understands WebVTT/SRT cues, `[00:12] Name: text`
/// lines and plain paragraphs; speaker names and timestamps are optional everywhere.
pub fn parse_transcript(text: &str) -> Vec<Segment> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim_start_matches('\u{feff}');
    let mut segs: Vec<Segment> = vec![];
    let push = |segs: &mut Vec<Segment>, start: Option<u64>, speaker: Option<String>, body: &str| {
        let body = body.trim();
        if body.is_empty() {
            return;
        }
        for piece in chunk_sentences(body, 600) {
            segs.push(Segment { seq: segs.len() as u32, start_ms: start, speaker: speaker.clone(), text: piece, src: None });
        }
    };
    let lines: Vec<&str> = text.lines().collect();
    let is_cue = |l: &str| l.contains("-->");
    if lines.iter().any(|l| is_cue(l)) {
        // WebVTT / SRT: cue timing line, then text lines until a blank line.
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i].trim();
            if is_cue(l) {
                let start = l.split("-->").next().and_then(|s| parse_clock(s.trim()));
                let mut body = String::new();
                i += 1;
                while i < lines.len() && !lines[i].trim().is_empty() {
                    if !body.is_empty() {
                        body.push(' ');
                    }
                    body.push_str(lines[i].trim());
                    i += 1;
                }
                // Strip WebVTT inline tags such as <c> and <v Name>.
                let mut clean = String::new();
                let mut in_tag = false;
                let mut speaker: Option<String> = None;
                let raw = body.clone();
                if let Some(rest) = raw.strip_prefix("<v ") {
                    if let Some(end) = rest.find('>') {
                        speaker = Some(rest[..end].trim().to_string());
                    }
                }
                for c in body.chars() {
                    match c {
                        '<' => in_tag = true,
                        '>' => in_tag = false,
                        _ if !in_tag => clean.push(c),
                        _ => {}
                    }
                }
                push(&mut segs, start, speaker, &clean);
            } else {
                i += 1;
            }
        }
        return segs;
    }
    let mut para = String::new();
    let flush_para = |para: &mut String, segs: &mut Vec<Segment>| {
        if !para.trim().is_empty() {
            let body = para.trim().to_string();
            push(segs, None, None, &body);
        }
        para.clear();
    };
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            flush_para(&mut para, &mut segs);
            continue;
        }
        let (ts, rest) = split_timestamp(line);
        let (speaker, body) = split_speaker(rest);
        if ts.is_some() || speaker.is_some() {
            flush_para(&mut para, &mut segs);
            push(&mut segs, ts, speaker, body);
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(line);
        }
    }
    flush_para(&mut para, &mut segs);
    segs
}

fn transcript_text(m: &Meeting) -> String {
    let mut s = String::new();
    for seg in &m.segments {
        if let Some(sp) = &seg.speaker {
            s.push_str(sp);
            s.push_str(": ");
        }
        s.push_str(&seg.text);
        s.push('\n');
    }
    s
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

fn timeline_line(seg: &Segment) -> String {
    let mut s = String::new();
    if let Some(ms) = seg.start_ms {
        s.push_str(&format!("[{}] ", clock(ms)));
    }
    if let Some(sp) = &seg.speaker {
        s.push_str(&format!("{sp}: "));
    }
    s.push_str(&seg.text);
    s
}

// ------------------------------------------------------------------ summary parsing

fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| match x {
                    Value::String(s) => Some(s.trim().to_string()),
                    Value::Object(o) => o.get("text").and_then(Value::as_str).map(|s| s.trim().to_string()),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .take(50)
                .collect()
        })
        .unwrap_or_default()
}

fn opt_str(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null")).map(str::to_string)
}

/// Extracts the JSON object from a model reply (tolerates code fences and chatter around it, including chatter that
/// itself has braces, such as "{name}" before the object or an example after it).
fn extract_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    if let Some(v) = serde_json::from_str::<Value>(&text[start..=end]).ok().filter(Value::is_object) {
        return Some(v);
    }
    // The widest span failed: read one value from each '{' and keep the first object that has a summary in it.
    let mut first: Option<Value> = None;
    for (i, _) in text.match_indices('{').take(64) {
        let mut it = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
        if let Some(Ok(v)) = it.next() {
            if v.get("overview").is_some() || v.get("summary").is_some() {
                return Some(v);
            }
            if v.is_object() && first.is_none() {
                first = Some(v);
            }
        }
    }
    first
}

/// Builds a [`Summary`] from the model's JSON reply. None when the reply is not the requested shape.
pub fn summary_from_json(v: &Value) -> Option<Summary> {
    let overview = opt_str(v, "overview").or_else(|| opt_str(v, "summary"))?;
    let action_items: Vec<ActionItem> = v
        .get("actionItems")
        .or_else(|| v.get("action_items"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let (text, owner, due) = match x {
                        Value::String(s) => (s.trim().to_string(), None, None),
                        Value::Object(_) => (opt_str(x, "text").or_else(|| opt_str(x, "task"))?, opt_str(x, "owner").or_else(|| opt_str(x, "assignee")), opt_str(x, "due").or_else(|| opt_str(x, "deadline"))),
                        _ => return None,
                    };
                    if text.is_empty() {
                        return None;
                    }
                    Some(ActionItem { id: new_id(), text, owner, due, done: false, source: Some("ai".into()) })
                })
                .take(50)
                .collect()
        })
        .unwrap_or_default();
    Some(Summary {
        overview,
        decisions: str_list(v.get("decisions").unwrap_or(&Value::Null)),
        action_items,
        risks: str_list(v.get("risks").unwrap_or(&Value::Null)),
        model: None,
        source: "model".into(),
        generated_at: now(),
        language: None,
        edited: false,
    })
}

/// Fallback when the model did not answer in the requested shape: the reply (if any) becomes the overview, decisions
/// and action items are lifted from lines of the transcript that state them explicitly.
pub fn heuristic_summary(m: &Meeting, model_text: &str) -> Summary {
    let decision_marks = ["decided", "decision", "agreed", "we will go with", "karar", "anlaştık", "kararlaştır"];
    // Only phrases that commit someone to a task: a bare "should" ("we should be fine") is opinion, not an action.
    let action_marks = ["action item", "action:", "todo", "to-do", "will send", "will prepare", "will follow up", "needs to", "i will ", "i'll ", "yapılacak", "görev", "eylem", "hazırlayacak", "gönderecek", "takip edecek", "halledecek"];
    let risk_marks = ["risk", "concern", "blocker", "blocked", "might delay", "may slip", "could be late", "may be late", "endişe", "engel", "gecikebilir", "gecikme riski", "sorun olabilir"];
    let mut decisions = vec![];
    let mut actions = vec![];
    let mut risks = vec![];
    for seg in &m.segments {
        let low = seg.text.to_lowercase();
        let line: String = seg.text.chars().take(240).collect();
        if decision_marks.iter().any(|k| low.contains(k)) && decisions.len() < 12 {
            decisions.push(line.clone());
        } else if action_marks.iter().any(|k| low.contains(k)) && actions.len() < 20 {
            actions.push(ActionItem { id: new_id(), text: line, owner: seg.speaker.clone(), due: None, done: false, source: Some("ai".into()) });
        } else if risk_marks.iter().any(|k| low.contains(k)) && risks.len() < 12 {
            risks.push(line);
        }
    }
    let overview = {
        let t = model_text.trim();
        let base = if t.is_empty() { m.segments.iter().take(3).map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ") } else { t.to_string() };
        base.chars().take(600).collect::<String>()
    };
    Summary { overview, decisions, action_items: actions, risks, model: None, source: "heuristic".into(), generated_at: now(), language: None, edited: false }
}

/// Comparable form of a summary line: lower case, no "Decision:"/"Action item:"/"Risk:" or speaker prefix, letters and
/// digits only.
fn summary_key(text: &str) -> String {
    let mut t = text.trim().to_lowercase();
    for prefix in ["decision:", "decided:", "action item:", "action:", "todo:", "risk:", "karar:", "görev:", "eylem:", "risk -", "- "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest.trim().to_string();
        }
    }
    // "You: I will send..." and "I will send..." are the same item
    if let Some((head, rest)) = t.split_once(": ") {
        if head.split_whitespace().count() <= 3 && !rest.is_empty() {
            t = rest.to_string();
        }
    }
    t.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same_item(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return a == b;
    }
    if a == b {
        return true;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    long.contains(short) && short.len() * 10 >= long.len() * 8
}

/// Each point appears once: repeats inside a list are dropped, and a line already listed as a decision is not repeated
/// as an action item or a risk (an action item is not repeated as a risk either).
pub fn dedupe_summary(s: &mut Summary) {
    let mut seen: Vec<String> = vec![];
    let keep = |text: &str, seen: &mut Vec<String>| {
        let k = summary_key(text);
        if seen.iter().any(|x| same_item(x, &k)) {
            false
        } else {
            seen.push(k);
            true
        }
    };
    s.decisions.retain(|d| keep(d, &mut seen));
    s.action_items.retain(|a| keep(&a.text, &mut seen));
    s.risks.retain(|r| keep(r, &mut seen));
}

fn summary_markdown(m: &Meeting, s: &Summary) -> String {
    let mut out = format!("# {}\n\n", m.title);
    out.push_str(&s.overview);
    out.push_str("\n\n");
    if !s.decisions.is_empty() {
        out.push_str("## Decisions\n\n");
        for d in &s.decisions {
            out.push_str(&format!("- {d}\n"));
        }
        out.push('\n');
    }
    if !s.action_items.is_empty() {
        out.push_str("## Action items\n\n");
        for a in &s.action_items {
            out.push_str(&format!("- [{}] {}\n", if a.done { "x" } else { " " }, action_line(a)));
        }
        out.push('\n');
    }
    if !s.risks.is_empty() {
        out.push_str("## Risks\n\n");
        for r in &s.risks {
            out.push_str(&format!("- {r}\n"));
        }
        out.push('\n');
    }
    out
}

fn action_line(a: &ActionItem) -> String {
    action_line_in(a, &Locale::default())
}

fn action_line_in(a: &ActionItem, loc: &Locale) -> String {
    let mut s = a.text.clone();
    if let Some(o) = &a.owner {
        s.push_str(&format!(" ({}: {o})", loc.t("owner", "sorumlu")));
    }
    if let Some(d) = &a.due {
        s.push_str(&format!(" ({}: {d})", loc.t("due", "son tarih")));
    }
    s
}

/// Language and time zone of the person exporting or sending: headings in their language (English or Turkish), the
/// date as it was on their calendar (a meeting at 01:30 in Istanbul is not dated the day before).
#[derive(Debug, Clone, Copy, Default)]
struct Locale {
    tr: bool,
    /// Minutes east of UTC (Istanbul: 180), as the page reports it.
    offset_min: i64,
}

impl Locale {
    fn of(p: &Value) -> Self {
        let tr = p_str(p, "language").is_some_and(|l| l.trim().to_lowercase().starts_with("tr"));
        let offset_min = p.get("tzOffsetMinutes").and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).filter(|m| m.abs() <= 14 * 60).unwrap_or(0);
        Self { tr, offset_min }
    }

    fn date(&self, ms: i64) -> String {
        chrono_date(ms.saturating_add(self.offset_min * 60_000))
    }

    fn t(&self, en: &'static str, tr: &'static str) -> &'static str {
        if self.tr {
            tr
        } else {
            en
        }
    }
}

// ------------------------------------------------------------------ model call

fn language_name(code: &str) -> &'static str {
    match code.to_lowercase().split(['-', '_']).next().unwrap_or("") {
        "tr" => "Turkish",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "ar" => "Arabic",
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        _ => "English",
    }
}

fn target_of(model: Option<&str>) -> Result<RouteTarget, RpcError> {
    match model.map(str::trim).filter(|s| !s.is_empty() && *s != "auto") {
        None => Ok(RouteTarget::Auto { tags: vec!["free".into()] }),
        Some(s) => {
            let model = s.parse::<ModelRef>().map_err(RpcError::invalid)?;
            Ok(RouteTarget::Model { model, fallbacks: vec![] })
        }
    }
}

/// A model that runs on a subscription the user signed into (Claude Code, Codex, Gemini CLI). Such models count as
/// "free" for routing, but a subscription has its own limits: a summary only uses one when the user picks it.
fn is_subscription_model(m: &ModelInfo) -> bool {
    matches!(m.pricing, Pricing::Subscription) || m.provider.ends_with("-cli") || m.tags.iter().any(|t| t == "subscription")
}

/// Routing for a summary. The automatic choice (and any fallback after the chosen model failed) never lands on a
/// subscription provider; a subscription model the user picked by hand stays allowed.
fn summary_prefs(models: &[ModelInfo], target: &RouteTarget) -> RoutingPrefs {
    let chosen = match target {
        RouteTarget::Model { model, .. } => Some(model.provider.as_str()),
        _ => None,
    };
    let mut ignore: Vec<String> = vec![];
    for m in models.iter().filter(|m| is_subscription_model(m)) {
        if Some(m.provider.as_str()) != chosen && !ignore.contains(&m.provider) {
            ignore.push(m.provider.clone());
        }
    }
    RoutingPrefs { ignore, ..RoutingPrefs::default() }
}

/// Who a failed summary names when the router chose and no model answered.
const AUTO_CHOICE: &str = "the automatic choice";

/// A summary whose model failed: the model and the kind of failure, never the provider's own answer.
fn summary_failed(model: &str, e: &ProviderError) -> RpcError {
    RpcError::unavailable(format!("the summary failed ({model}: {})", super::feat_talk::provider_failure_reason(e)))
}

/// One tool-less model call returning the full text and the model that answered.
/// `stop` cancels the call (the user pressed Cancel on the summary): the answer is `SUMMARY_CANCELLED`.
async fn ask_model(ctx: &UiCtx, target: &RouteTarget, prefs: &RoutingPrefs, system: &str, prompt: String, max_tokens: u32, stop: &CancellationToken) -> Result<(String, Option<ModelRef>), RpcError> {
    let model = match target {
        RouteTarget::Model { model, .. } => model.model.clone(),
        _ => String::new(),
    };
    let req = ChatRequest { model, system: Some(system.to_string()), messages: vec![Message::user_text(prompt)], max_tokens: Some(max_tokens), temperature: Some(0.2), ..Default::default() };
    let cancel = stop.child_token();
    let run = async {
        let (used, mut stream) = ctx.deps.router.chat_stream(target, prefs, req, cancel.clone()).await.map_err(|e| match (target, &e) {
            // Automatic choice with no free model left once subscriptions are set aside: say what to do instead.
            (RouteTarget::Auto { .. }, ProviderError::ModelNotFound { .. }) => {
                RpcError::unavailable("no model is ready for an automatic summary (models of signed-in apps are only used when you pick one); add a key in Accounts & models or choose a model").with_detail_code("NO_AUTO_MODEL")
            }
            (RouteTarget::Model { model, .. }, e) => summary_failed(&model.to_string(), e).with_detail_code("MODEL_UNREACHABLE"),
            (_, e) => summary_failed(AUTO_CHOICE, e).with_detail_code("MODEL_UNREACHABLE"),
        })?;
        let mut text = String::new();
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(StreamEvent::TextDelta { text: t }) => text.push_str(&t),
                Ok(StreamEvent::Done { .. }) => break,
                Ok(_) => {}
                Err(e) => return Err(summary_failed(&used.to_string(), &e).with_detail_code("MODEL_FAILED")),
            }
        }
        Ok((text, Some(used)))
    };
    let timed = tokio::time::timeout(std::time::Duration::from_secs(SUMMARY_TIMEOUT_SECS), run);
    tokio::select! {
        r = timed => match r {
            Ok(r) => r,
            Err(_) => {
                cancel.cancel();
                Err(RpcError::unavailable("the model took too long to answer").with_detail_code("MODEL_TIMEOUT"))
            }
        },
        _ = stop.cancelled() => Err(summary_cancelled()),
    }
}

fn no_transcript() -> RpcError {
    RpcError::invalid("this meeting has no transcript to summarize yet").with_detail_code("NO_TRANSCRIPT")
}

fn summary_cancelled() -> RpcError {
    RpcError::invalid("the summary was cancelled").with_detail_code("SUMMARY_CANCELLED")
}

/// Tell the meeting's windows how far its summary is: model call `part` of `parts` (a long transcript is summarized
/// in pieces first, then the pieces are combined: "part 3/9"), or how it ended (`done`, `cancelled`, `failed`).
fn summary_progress(ctx: &UiCtx, id: &str, state: &str, part: usize, parts: usize) {
    ctx.emit_event(rec::EVENT, json!({ "kind": "summary", "meetingId": id, "state": state, "part": part, "parts": parts, "ts": now() }));
}

const SUMMARY_SYSTEM: &str = "You turn meeting transcripts into structured notes. You never invent facts: every decision and action item must be stated in the transcript. Speakers may be unlabeled; do not guess who spoke.";

fn summary_prompt(m: &Meeting, body: &str, language: &str, partial: bool) -> String {
    let lang = language_name(language);
    let mut p = String::new();
    p.push_str("Meeting transcript notes\n");
    p.push_str(&format!("Title: {}\n", m.title));
    if !m.participants.is_empty() {
        p.push_str(&format!("Participants: {}\n", m.participants.join(", ")));
    }
    if !m.notes.trim().is_empty() {
        let notes: String = m.notes.chars().take(2000).collect();
        p.push_str(&format!("The user's own notes (they steer what matters):\n{notes}\n"));
    }
    p.push_str("\nTranscript:\n");
    p.push_str(body);
    p.push_str("\n\n");
    if partial {
        p.push_str(&format!("Write short bullet notes (in {lang}) of the key points, decisions, tasks (with owner and due date when stated) and risks in THIS part of the meeting. Plain text, no JSON."));
    } else {
        p.push_str(&format!(
            "Reply with ONLY one JSON object (no code fences) written in {lang}:\n{{\"overview\": \"2-4 sentence summary\", \"decisions\": [\"...\"], \"actionItems\": [{{\"text\": \"...\", \"owner\": \"name or null\", \"due\": \"date or null\"}}], \"risks\": [\"...\"]}}\nUse empty arrays when the transcript has no decisions, action items or risks."
        ));
    }
    p
}

/// Summarizes the meeting through the user's chosen model (or the automatic route). Long transcripts are reduced in
/// pieces first. Each model call is reported as a progress event; `stop` ends it at the next await.
async fn run_summary(ctx: &UiCtx, m: &Meeting, model: Option<&str>, language: &str, stop: &CancellationToken) -> Result<Summary, RpcError> {
    let target = target_of(model)?;
    let prefs = summary_prefs(&ctx.deps.router.list_models().await, &target);
    let full = transcript_text(m);
    if full.trim().is_empty() {
        return Err(no_transcript());
    }
    let mut used: Option<ModelRef> = None;
    let body = if full.chars().count() > CHUNK_CHARS {
        let chunks = chunk_sentences(&full.replace('\n', " \n "), CHUNK_CHARS);
        if chunks.len() > MAX_CHUNKS {
            return Err(RpcError::invalid("the transcript is too long to summarize in one go (split the meeting)").with_detail_code("TRANSCRIPT_TOO_LONG"));
        }
        let total = chunks.len();
        let mut notes = String::new();
        for (i, c) in chunks.iter().enumerate() {
            summary_progress(ctx, &m.id, "running", i + 1, total + 1);
            let (t, u) = ask_model(ctx, &target, &prefs, SUMMARY_SYSTEM, summary_prompt(m, c, language, true), 900, stop).await?;
            used = u.or(used);
            notes.push_str(&format!("Part {}/{}:\n{}\n\n", i + 1, total, t.trim()));
        }
        summary_progress(ctx, &m.id, "running", total + 1, total + 1);
        notes
    } else {
        summary_progress(ctx, &m.id, "running", 1, 1);
        full
    };
    let (reply, u) = ask_model(ctx, &target, &prefs, SUMMARY_SYSTEM, summary_prompt(m, &body, language, false), 1500, stop).await?;
    used = u.or(used);
    let mut s = match extract_json(&reply).as_ref().and_then(summary_from_json) {
        Some(s) => s,
        None => heuristic_summary(m, &reply),
    };
    dedupe_summary(&mut s);
    s.model = used.map(|u| u.to_string());
    s.language = Some(language.to_string());
    Ok(s)
}

// ------------------------------------------------------------------ transcription

fn media(ctx: &UiCtx) -> Result<Arc<pm_media::MediaHub>, RpcError> {
    ctx.deps.extras.media.clone().ok_or_else(|| RpcError::unavailable("the media studio is not set up in this build, so audio cannot be transcribed here (you can still paste a transcript)").with_detail_code("MEDIA_UNAVAILABLE"))
}

fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' }).collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    let cleaned: String = cleaned.chars().take(80).collect();
    if cleaned.is_empty() {
        "recording".into()
    } else {
        cleaned
    }
}

/// Brings a `transcribing` meeting up to date with its media jobs (also after an app restart).
async fn reconcile(ctx: &UiCtx, m: &mut Meeting) {
    if m.status == "recording" {
        rec::recover_interrupted(ctx, m).await;
        return;
    }
    if m.status != "transcribing" {
        return;
    }
    let job = m.job.clone();
    let Some(outcome) = job_outcome(ctx, job.as_ref()).await else { return };
    // Applied to the current record under the write lock: an edit, a cancel or another reader's pass saved
    // meanwhile is never overwritten with this older copy.
    let rec = rec::recorder(ctx);
    let _w = rec.write.lock().await;
    let Ok(mut cur) = load(ctx, &m.id).await else { return };
    if cur.status == "transcribing" && cur.job == job {
        apply_outcome(&mut cur, outcome);
        if save(ctx, &cur).await.is_ok() {
            changed(ctx, &cur, "transcribed");
        }
    }
    *m = cur;
}

/// How a meeting's transcription ended.
enum Outcome {
    Text(String),
    /// (stable code, English text)
    Failed(&'static str, String),
}

/// The result of the meeting's media jobs. `None` while they still run (or there is no media service).
async fn job_outcome(ctx: &UiCtx, job: Option<&JobRef>) -> Option<Outcome> {
    let Some(job) = job else {
        return Some(Outcome::Failed("TRANSCRIPTION_NO_JOB", "no transcription job is attached to this meeting".into()));
    };
    let hub = media(ctx).ok()?;
    let jobs: Vec<MediaJob> = hub.list_jobs(500).await.into_iter().filter(|j| job.job_ids.contains(&j.id)).collect();
    if jobs.is_empty() {
        return Some(Outcome::Failed("TRANSCRIPTION_LOST", "the transcription job was lost (the app was restarted); add the file again".into()));
    }
    if jobs.iter().any(|j| matches!(j.status, MediaJobStatus::Queued | MediaJobStatus::Running)) {
        return None;
    }
    // Silence or music often comes back as "Thanks for watching!": that is no transcript.
    let real_text = |t: &str| !t.trim().is_empty() && !stt::is_hallucination(t);
    let done = jobs.iter().find(|j| j.status == MediaJobStatus::Succeeded && j.assets.iter().any(|a| a.text.as_deref().is_some_and(real_text)));
    if let Some(j) = done {
        let text = j.assets.iter().filter_map(|a| a.text.clone()).filter(|t| real_text(t)).collect::<Vec<_>>().join("\n\n");
        return Some(Outcome::Text(text.chars().take(MAX_TRANSCRIPT_CHARS).collect()));
    }
    if jobs.iter().all(|j| j.status == MediaJobStatus::Cancelled) {
        return Some(Outcome::Failed("TRANSCRIPTION_CANCELLED", "transcription was cancelled".into()));
    }
    Some(match jobs.iter().find_map(|j| j.error.as_deref().map(|e| (&j.model, e))) {
        Some((model, e)) => Outcome::Failed("TRANSCRIPTION_FAILED", format!("transcription failed ({model}: {})", super::feat_talk::job_failure_reason(e))),
        None => Outcome::Failed("TRANSCRIPTION_EMPTY", "the transcription returned no text".into()),
    })
}

fn apply_outcome(m: &mut Meeting, outcome: Outcome) {
    let job = m.job.take().unwrap_or_default();
    match outcome {
        Outcome::Text(text) => {
            let id = job.audio_id.unwrap_or_default();
            let offset = m.recordings.iter().chain(&m.audio).find(|a| a.key() == id).and_then(|a| a.offset_ms);
            let mut heard = parse_transcript(&text);
            for s in heard.iter_mut() {
                s.start_ms = s.start_ms.map(|t| t.saturating_add(offset.unwrap_or(0)));
            }
            if job.replace_all {
                m.segments.clear();
            }
            m.put_heard(&id, offset, heard);
            m.status = "ready".into();
            m.transcript_updated_at = Some(now());
            m.clear_error();
        }
        Outcome::Failed(code, message) => {
            m.status = if m.segments.is_empty() { "failed".into() } else { "ready".into() };
            m.set_error(code, message);
        }
    }
    m.updated_at = now();
}

async fn transcribe(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = need(p, "id")?;
    let rec = rec::recorder(ctx);
    // One start at a time per meeting: the second click (or window) is refused before it writes a file or starts a job.
    let Some(claim) = rec.claim_transcription(id) else { return Err(already_transcribing()) };
    let m = load(ctx, id).await?;
    refuse_busy(ctx, &m)?;
    let hub = media(ctx)?;
    let models: Vec<ModelRef> = {
        let mut v = vec![];
        for s in crate::wire::p_str_list(p, "models") {
            v.push(s.parse::<ModelRef>().map_err(RpcError::invalid)?);
        }
        v
    };
    if models.is_empty() {
        return Err(RpcError::invalid("choose a transcription model").with_detail_code("NO_MODEL_CHOSEN"));
    }
    if p_bool(p, "existingAudio") == Some(true) {
        // Audio Polymind already keeps for this meeting: the newest, or the one named by `audioId`.
        let wanted = p_str(p, "audioId");
        let a = (m.recordings.iter().chain(&m.audio))
            .rfind(|a| wanted.is_none_or(|w| a.key() == w))
            .filter(|a| std::path::Path::new(&a.path).is_file())
            .cloned()
            .ok_or_else(|| RpcError::invalid("this meeting has no saved audio to transcribe").with_detail_code("NO_AUDIO"))?;
        return start_transcription(ctx, &hub, id, p, models, a, false, &claim.stop).await;
    }
    // Every added file gets a folder of its own, so it never overwrites audio the meeting already has. A refused call
    // leaves nothing behind.
    let meeting_dir = meetings_dir(ctx).join(id);
    let up = format!("up-{}", new_id());
    let dir = meeting_dir.join(&up);
    let started = match store_upload(ctx, p, &dir).await {
        Ok((path, name)) => {
            let size = tokio::fs::metadata(&path).await.map(|md| md.len()).unwrap_or(0);
            let audio = AudioRef { id: up, path: path.to_string_lossy().to_string(), name, size, offset_ms: None };
            start_transcription(ctx, &hub, id, p, models, audio, true, &claim.stop).await
        }
        Err(e) => Err(e),
    };
    if started.is_err() {
        let _ = tokio::fs::remove_dir_all(&dir).await;
        // only when it is empty, so nothing else goes
        let _ = tokio::fs::remove_dir(&meeting_dir).await;
    }
    started
}

/// Saves the file of a `transcribe` call (`audioBase64` + `fileName`, or a `path`) in `dir`: (path, name).
async fn store_upload(ctx: &UiCtx, p: &Value, dir: &std::path::Path) -> Result<(PathBuf, String), RpcError> {
    let make_dir = || async { tokio::fs::create_dir_all(dir).await.map_err(|e| RpcError::unavailable(format!("cannot create the meeting folder: {e}"))) };
    let tr = crate::translate::prefers_turkish(ctx);
    if let Some(b64) = p_str(p, "audioBase64").filter(|s| !s.is_empty()) {
        if b64.len() > MAX_UPLOAD_BYTES * 4 / 3 + 16 {
            return Err(too_large());
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|_| RpcError::invalid("the file data is not valid base64").with_detail_code("BAD_FILE_DATA"))?;
        // Checked here, before anything is sent to a cloud model: a text or image file renamed to .wav only wastes
        // a request and comes back as a provider error.
        if !looks_like_media(&bytes[..bytes.len().min(64)]) {
            return Err(not_audio(tr));
        }
        let name = media_file_name(safe_file_name(p_str(p, "fileName").unwrap_or("recording.webm")), &bytes[..bytes.len().min(64)]).ok_or_else(|| not_audio(tr))?;
        let target = dir.join(&name);
        make_dir().await?;
        tokio::fs::write(&target, &bytes).await.map_err(|e| RpcError::unavailable(format!("cannot save the file: {e}")))?;
        return Ok((target, name));
    }
    let Some(src) = p_str(p, "path").filter(|s| !s.trim().is_empty()) else {
        return Err(RpcError::invalid("give a file (audioBase64 + fileName) or a path"));
    };
    let raw = PathBuf::from(src.trim());
    let refused = if tr {
        "Bu dosya kullanılamaz: kendi klasörlerinizden bir ses ya da video dosyası seçin"
    } else {
        "this file cannot be used: pick an audio or video file from your own folders"
    };
    // One answer for "missing", "not allowed here" and "not audio", so the call cannot be used to probe which
    // files exist on this computer.
    let (src, name) = tokio::task::spawn_blocking(move || {
        let (src, head) = allowed_audio_source(&raw, &user_file_roots())?;
        let name = media_file_name(safe_file_name(&src.file_name()?.to_string_lossy()), &head)?;
        Some((src, name))
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| RpcError::invalid(refused).with_detail_code("FILE_NOT_ALLOWED"))?;
    let target = dir.join(&name);
    make_dir().await?;
    tokio::fs::copy(&src, &target).await.map_err(|e| RpcError::unavailable(format!("cannot copy the file: {e}")))?;
    Ok((target, name))
}

/// Starts the media jobs for `audio` and marks the meeting "transcribing". `added`: the user added this file now, so
/// it becomes the meeting's audio and its text the whole transcript. `stop`: the user cancelled before it had started.
#[allow(clippy::too_many_arguments)] // one caller, everything it has prepared
async fn start_transcription(ctx: &UiCtx, hub: &Arc<pm_media::MediaHub>, id: &str, p: &Value, models: Vec<ModelRef>, audio: AudioRef, added: bool, stop: &CancellationToken) -> RpcResult {
    if stop.is_cancelled() {
        return Err(transcription_cancelled());
    }
    let req = MediaRequest {
        kind: Some(MediaKind::Transcription),
        models: models.clone(),
        input_path: Some(audio.path.clone()),
        language: p_str(p, "language").map(str::to_string).filter(|s| s != "auto"),
        ..Default::default()
    };
    let jobs = hub.generate_checked(req).await.map_err(|e| transcribe_refused(e, crate::translate::prefers_turkish(ctx)))?;
    let job_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
    // Copying a large file and queueing take a while: the record is read again under the write lock, so an edit
    // saved meanwhile is kept, and a meeting deleted or being recorded meanwhile is left alone.
    let rec = rec::recorder(ctx);
    let w = rec.write.lock().await;
    // (a cancel takes the same lock: it is either seen here or finds the saved job)
    let fresh = load(ctx, id).await.and_then(|f| if stop.is_cancelled() { Err(transcription_cancelled()) } else { refuse_busy(ctx, &f).map(|_| f) });
    let mut m = match fresh {
        Ok(f) => f,
        Err(e) => {
            drop(w);
            hub.discard_jobs(&job_ids).await;
            return Err(e);
        }
    };
    m.job = Some(JobRef { job_ids: job_ids.clone(), models: models.iter().map(|x| x.to_string()).collect(), started_at: now(), audio_id: Some(audio.key().to_string()), replace_all: added });
    let stale = if added { replace_upload(&mut m, audio) } else { vec![] };
    m.status = "transcribing".into();
    m.clear_error();
    if m.source == "manual" || m.segments.is_empty() {
        m.source = "audio".into();
    }
    m.updated_at = now();
    if let Err(e) = save(ctx, &m).await {
        drop(w);
        hub.discard_jobs(&job_ids).await;
        return Err(e);
    }
    drop(w);
    for a in stale {
        let _ = tokio::fs::remove_dir_all(meetings_dir(ctx).join(id).join(&a.id)).await;
    }
    changed(ctx, &m, "transcribing");
    Ok(json!({ "meeting": full_view(&m), "jobs": pm_media::jobs_json(&jobs) }))
}

/// Makes the added file the meeting's audio and returns the copies of earlier added files that are no longer of use:
/// not the previous audio, and no line of the transcript came from them. Recordings are always kept.
fn replace_upload(m: &mut Meeting, audio: AudioRef) -> Vec<AudioRef> {
    let current = [audio.key().to_string(), m.audio.as_ref().map(|a| a.key().to_string()).unwrap_or_default()];
    m.add_audio(audio);
    let used = |a: &AudioRef| !a.id.starts_with("up-") || current.contains(&a.id) || m.segments.iter().any(|s| s.src.as_deref() == Some(a.key()));
    let (keep, stale): (Vec<_>, Vec<_>) = m.recordings.iter().cloned().partition(used);
    m.recordings = keep;
    stale
}

fn transcription_cancelled() -> RpcError {
    RpcError::invalid("transcription was cancelled").with_detail_code("TRANSCRIPTION_CANCELLED")
}

fn not_audio(tr: bool) -> RpcError {
    RpcError::invalid(if tr { "bu dosya ses ya da video değil" } else { "this file is not audio or video" }).with_detail_code("NOT_AUDIO")
}

/// The name an added file is saved under. The media hub and the providers tell the format by the ending, so a file
/// without a known one ("Yeni kayıt", "call.bin") gets the ending of what it holds; `None` when that is unknown too.
fn media_file_name(name: String, head: &[u8]) -> Option<String> {
    let known = |n: &str| std::path::Path::new(n).extension().and_then(|e| e.to_str()).is_some_and(pm_media::can_transcribe_ext);
    if known(&name) {
        return Some(name);
    }
    let ext = match pm_media::util::sniff(head) {
        Some((ext, _)) => ext,
        None if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"AVI ") => "avi",
        None if head.starts_with(b"RIFF") => "wav",
        None if head.starts_with(b"FORM") => "aiff",
        None if head.starts_with(b"caff") => "caf",
        None if head.starts_with(b"#!AMR") => "amr",
        None if head.starts_with(&[0x30, 0x26, 0xB2, 0x75]) => "wma",
        None => return None,
    };
    let name = format!("{name}.{ext}");
    known(&name).then_some(name)
}

fn already_transcribing() -> RpcError {
    RpcError::invalid("this meeting is already being transcribed").with_detail_code("MEETING_TRANSCRIBING")
}

/// The refusal of an upload over [`MAX_UPLOAD_BYTES`] (the limit in MB is in the text and in `details.max`).
fn too_large() -> RpcError {
    RpcError::invalid(format!("the file is too large to send ({} MB limit); pick it by path instead", MAX_UPLOAD_BYTES / 1_000_000))
        .with_details(json!({ "code": "FILE_TOO_LARGE", "reason": "FILE_TOO_LARGE", "max": MAX_UPLOAD_BYTES }))
}

/// A transcription the media hub refused before any job started: a silent recording is `NO_SPEECH` (the UI words it
/// in its own language), any other refusal keeps the hub's stable code.
fn transcribe_refused(e: pm_media::GenerateError, tr: bool) -> RpcError {
    match e {
        pm_media::GenerateError::Invalid(i) if i.code == "no_speech" => RpcError::invalid(if tr { "konuşma bulunamadı: kayıt sessiz".into() } else { i.message }).with_detail_code("NO_SPEECH"),
        pm_media::GenerateError::Invalid(i) if i.code == "input_not_audio" => not_audio(tr),
        pm_media::GenerateError::Invalid(i) => RpcError::invalid(i.message).with_details(json!({ "code": i.code, "reason": i.code })),
        pm_media::GenerateError::Other(e) => e.into(),
    }
}

/// Folders a meeting recording may be picked from by path: the user's home folder, the temp folder and removable
/// drives. System folders, other users' folders and app internals are not on the list.
pub(crate) fn user_file_roots() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["HOME", "USERPROFILE"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    v.push(std::env::temp_dir());
    if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/Volumes"));
    } else if cfg!(unix) {
        v.extend(["/media", "/mnt", "/run/media"].iter().map(PathBuf::from));
    }
    v
}

/// The real path of a user file, or `None` when it must not be touched: not absolute, missing, not a regular file,
/// outside `roots` (compared after resolving `..` and symlinks) or inside a hidden folder such as `~/.ssh`.
pub(crate) fn allowed_user_file(path: &std::path::Path, roots: &[PathBuf]) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let real = std::fs::canonicalize(path).ok()?;
    if !std::fs::metadata(&real).ok()?.is_file() {
        return None;
    }
    let root = roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).filter(|r| real.starts_with(r)).max_by_key(|r| r.components().count())?;
    let rel = real.strip_prefix(&root).ok()?;
    if rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')) {
        return None;
    }
    Some(real)
}

/// The real path of a recording picked by path, or `None` when it must not be used: missing, not a regular file,
/// outside `roots` (compared after resolving `..` and symlinks), inside a hidden folder such as `~/.ssh`, or not audio
/// or video by its first bytes. Comes with those bytes.
fn allowed_audio_source(path: &std::path::Path, roots: &[PathBuf]) -> Option<(PathBuf, Vec<u8>)> {
    use std::io::Read as _;
    let real = allowed_user_file(path, roots)?;
    let mut head = [0u8; 64];
    let n = std::fs::File::open(&real).ok()?.read(&mut head).ok()?;
    looks_like_media(&head[..n]).then(|| (real, head[..n].to_vec()))
}

/// Whether the first bytes of a file can be audio or video. Known containers pass; an image, an empty file or plain
/// text is refused. Unknown binary data passes (an unusual codec is the model's call, not ours).
pub(crate) fn looks_like_media(head: &[u8]) -> bool {
    if head.is_empty() {
        return false;
    }
    if let Some((_, mime)) = pm_media::util::sniff(head) {
        return !mime.starts_with("image/");
    }
    const MAGIC: &[&[u8]] = &[b"RIFF", b"FORM", b"caff", b"#!AMR", b"OggS", &[0x30, 0x26, 0xB2, 0x75]];
    if MAGIC.iter().any(|m| head.starts_with(m)) {
        return true;
    }
    // Text (letters, digits, punctuation, line breaks only) is not audio.
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        // The sample may end in the middle of a letter.
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or(""),
        Err(_) => return true,
    };
    !text.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
}

/// A meeting that is being transcribed or recorded cannot start another transcription.
fn refuse_busy(ctx: &UiCtx, m: &Meeting) -> Result<(), RpcError> {
    if m.status == "transcribing" {
        return Err(already_transcribing());
    }
    // The recorder's own state, not the stored status: a meeting left "recording" by a crash is not busy.
    if rec::is_active(ctx, &m.id) {
        return Err(RpcError::invalid("this meeting is being recorded; stop the recording first").with_detail_code("MEETING_RECORDING"));
    }
    Ok(())
}

async fn cancel_transcription(ctx: &UiCtx, p: &Value) -> RpcResult {
    let rec = rec::recorder(ctx);
    let _w = rec.write.lock().await;
    let mut m = load(ctx, need(p, "id")?).await?;
    if let (Some(job), Ok(hub)) = (m.job.clone(), media(ctx)) {
        for id in &job.job_ids {
            hub.cancel(id);
        }
    }
    // One that is still being prepared (a large file is being copied) has no job yet: it stops before it is saved.
    let mut cancelled = rec.cancel_transcription_start(&m.id);
    if m.status == "transcribing" {
        cancelled = true;
        m.status = if m.segments.is_empty() { "empty".into() } else { "ready".into() };
        m.job = None;
        m.clear_error();
        m.updated_at = now();
        save(ctx, &m).await?;
        changed(ctx, &m, "updated");
    }
    Ok(json!({ "meeting": full_view(&m), "cancelled": cancelled }))
}

// ------------------------------------------------------------------ views

fn list_view(m: &Meeting) -> Value {
    json!({
        "id": m.id, "title": m.title, "date": m.date, "participants": m.participants, "projectId": m.project_id, "calendarEventId": m.calendar_event_id,
        "status": m.status, "source": m.source, "segmentCount": m.segments.len(),
        "hasSummary": m.summary.is_some(), "actionOpen": m.summary.as_ref().map(|s| s.action_items.iter().filter(|a| !a.done).count()).unwrap_or(0),
        "overview": m.summary.as_ref().map(|s| s.overview.chars().take(280).collect::<String>()),
        "hasAudio": m.audio.is_some(), "updatedAt": m.updated_at, "createdAt": m.created_at,
    })
}

const TRANSCRIPTION_FAILED: &str = "the transcription failed";

/// "nothing could be transcribed live (<why>); ..."
const LIVE_FAILED: (&str, &str) = ("nothing could be transcribed live (", "); the audio was saved, you can transcribe the recording file");

fn live_failed(why: &str) -> String {
    format!("{}{why}{}", LIVE_FAILED.0, LIVE_FAILED.1)
}

/// The saved failure of a meeting. Older versions put the provider's own answer in it: a text that is not one of ours
/// is told in general words.
fn saved_error(m: &Meeting) -> Option<String> {
    let e = m.error.clone()?;
    Some(match m.error_code.as_deref() {
        Some("TRANSCRIPTION_FAILED") if failure_text_tr(&e).is_none() => TRANSCRIPTION_FAILED.into(),
        Some("LIVE_TRANSCRIPTION_FAILED") if failure_text_tr(&e).is_none() => live_failed(TRANSCRIPTION_FAILED),
        _ => e,
    })
}

/// Why a piece of speech has no text (`stt::Engine::transcribe`), in Turkish.
fn heard_error_tr(e: &str) -> Option<String> {
    if e == TRANSCRIPTION_FAILED {
        return Some("yazıya dökme başarısız oldu".into());
    }
    if e == stt::NO_MEDIA {
        return Some("bu sürümde medya stüdyosu kurulu değil".into());
    }
    if let Some(rest) = e.strip_prefix("cannot write the chunk: ") {
        return Some(format!("ses parçası yazılamadı: {rest}"));
    }
    let shared = e.starts_with("no transcription model is usable") || e.starts_with("cannot create the temporary folder: ");
    super::feat_talk::model_failure_tr(e).or_else(|| shared.then(|| super::feat_talk::talk_error_tr(e)).flatten())
}

/// The Turkish form of the failure texts that name a model, for the page of a Turkish window. The other texts of this
/// file are translated by the page.
fn failure_text_tr(msg: &str) -> Option<String> {
    if msg == TRANSCRIPTION_FAILED {
        return Some("Yazıya dökme başarısız oldu".into());
    }
    let inside = |start: &str, end: &str| msg.strip_prefix(start).and_then(|r| r.strip_suffix(end));
    if let Some(why) = inside("the summary failed (", ")") {
        let why = super::feat_talk::model_failure_tr(why)?;
        return Some(format!("Özet yazılamadı ({})", why.replacen(AUTO_CHOICE, "otomatik seçim", 1)));
    }
    if let Some(why) = inside("transcription failed (", ")") {
        return super::feat_talk::model_failure_tr(why).map(|w| format!("Yazıya dökme başarısız oldu ({w})"));
    }
    if let Some(why) = inside(LIVE_FAILED.0, LIVE_FAILED.1) {
        return heard_error_tr(why).map(|w| format!("Canlı olarak hiçbir şey yazıya dökülemedi ({w}); ses kaydedildi, kayıt dosyasını yazıya dökebilirsiniz"));
    }
    if let Some(why) = msg.strip_prefix(CHUNK_FAILED) {
        return heard_error_tr(why).map(|w| format!("Bir konuşma parçası yazıya dökülemedi: {w}"));
    }
    heard_error_tr(msg)
}

const CHUNK_FAILED: &str = "A speech chunk could not be transcribed: ";

/// Puts the failure texts in `v` (fields `keys`) in Turkish.
fn texts_tr(v: &mut Value, keys: &[&str]) {
    for k in keys {
        if let Some(t) = v.get(*k).and_then(Value::as_str).and_then(failure_text_tr) {
            v[*k] = json!(t);
        }
    }
}

/// An answer in the language of the window that asked: the failure texts of the meeting, of the recording that runs,
/// of the listed jobs, or the error itself. Codes are the same in both languages.
fn in_reader_language(ctx: &UiCtx, answer: RpcResult) -> RpcResult {
    if !crate::translate::prefers_turkish(ctx) {
        return answer;
    }
    match answer {
        Ok(mut v) => {
            if v.is_object() {
                texts_tr(&mut v, &["lastError"]);
            }
            if let Some(m) = v.get_mut("meeting").filter(|m| m.is_object()) {
                texts_tr(m, &["error"]);
            }
            for j in v.get_mut("jobs").and_then(Value::as_array_mut).into_iter().flatten().filter(|j| j.is_object()) {
                texts_tr(j, &["error"]);
            }
            Ok(v)
        }
        Err(mut e) => {
            if let Some(t) = failure_text_tr(&e.message) {
                e.message = t;
            }
            Err(e)
        }
    }
}

fn full_view(m: &Meeting) -> Value {
    let mut v = serde_json::to_value(m).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("error".into(), json!(saved_error(m)));
        o.insert("segmentCount".into(), json!(m.segments.len()));
        // The audio path is shown as a file name only.
        let kept = o.get_mut("recordings").and_then(Value::as_array_mut).map(|a| a.iter_mut().collect::<Vec<_>>()).unwrap_or_default();
        for ao in kept.into_iter().filter_map(Value::as_object_mut) {
            if ao.get("id").and_then(Value::as_str) == Some("") {
                // saved before audio had ids: the path names it, and paths stay here
                ao.remove("id");
            }
            ao.remove("path");
        }
        if let Some(ao) = o.get_mut("audio").and_then(Value::as_object_mut) {
            ao.remove("path");
        }
        if let Some(jo) = o.get_mut("job").and_then(Value::as_object_mut) {
            jo.remove("audioId");
        }
        o.remove("recOffsetMs");
        for seg in o.get_mut("segments").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
            seg.remove("src");
        }
    }
    v
}

async fn project_names(ctx: &UiCtx) -> std::collections::HashMap<String, String> {
    ctx.deps.store.list_projects().await.unwrap_or_default().into_iter().map(|p| (p.id, p.name)).collect()
}

fn live_recording_caps() -> Value {
    let d = pm_audio_capture::list_devices(pm_audio_capture::BackendMode::from_env());
    json!({ "microphone": !d.mics.is_empty(), "systemAudio": d.system.supported, "systemAudioReason": d.system.reason, "platform": d.platform, "native": true, "demo": d.fake })
}

async fn capabilities(ctx: &Arc<UiCtx>) -> RpcResult {
    rec::ensure_detector(ctx);
    let mut models = vec![];
    let transcription = match &ctx.deps.extras.media {
        Some(hub) => {
            for mi in hub.list_models().await.into_iter().filter(|m| m.kind == MediaKind::Transcription) {
                models.push(json!({ "ref": mi.model.to_string(), "name": mi.display_name, "free": mi.free, "needsKey": mi.needs_key, "local": mi.local, "description": mi.description }));
            }
            true
        }
        None => false,
    };
    Ok(json!({
        "transcription": { "available": transcription, "models": models },
        // Native recording (`polymind.meetings.record.*`): microphone and the audio of the meeting app, with a live
        // transcript. `systemAudio` says whether this computer can capture other apps' audio at all.
        "liveRecording": live_recording_caps(),
        "summaries": true,
        "limits": { "uploadBytes": MAX_UPLOAD_BYTES, "transcriptChars": MAX_TRANSCRIPT_CHARS },
    }))
}

async fn list(ctx: &UiCtx, p: &Value) -> RpcResult {
    let mut all = load_all(ctx).await;
    for m in all.iter_mut() {
        reconcile(ctx, m).await;
    }
    let q = p_str(p, "query").map(folded).filter(|s| !s.is_empty());
    let project = p_str(p, "projectId").filter(|s| !s.is_empty());
    let names = project_names(ctx).await;
    all.retain(|m| {
        project.map(|pid| m.project_id.as_deref() == Some(pid)).unwrap_or(true)
            && q.as_ref()
                .map(|q| folded(&m.title).contains(q) || m.participants.iter().any(|x| folded(x).contains(q)) || m.segments.iter().any(|s| folded(&s.text).contains(q)) || folded(&m.notes).contains(q))
                .unwrap_or(true)
    });
    all.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.created_at.cmp(&a.created_at)));
    let meetings: Vec<Value> = all
        .iter()
        .map(|m| {
            let mut v = list_view(m);
            v["projectName"] = json!(m.project_id.as_ref().and_then(|id| names.get(id)));
            v
        })
        .collect();
    Ok(json!({ "meetings": meetings }))
}

async fn get(ctx: &UiCtx, p: &Value) -> RpcResult {
    let mut m = load(ctx, need(p, "id")?).await?;
    reconcile(ctx, &mut m).await;
    let names = project_names(ctx).await;
    let mut v = full_view(&m);
    v["projectName"] = json!(m.project_id.as_ref().and_then(|id| names.get(id)));
    Ok(json!({ "meeting": v }))
}

// ------------------------------------------------------------------ create / update / delete

async fn check_project(ctx: &UiCtx, id: &str) -> Result<(), RpcError> {
    if ctx.deps.store.list_projects().await?.iter().any(|p| p.id == id) {
        Ok(())
    } else {
        Err(RpcError::invalid("that project does not exist").with_detail_code("PROJECT_NOT_FOUND"))
    }
}

fn parse_date(p: &Value) -> Option<i64> {
    // Up to the year 9999: a larger value would overflow the date arithmetic of the exports.
    p.get("date").and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).filter(|d| *d > 0 && *d < MAX_DATE_MS)
}

const MAX_DATE_MS: i64 = 253_402_300_799_999;

/// The transcript of a create or update call, when it has one.
fn transcript_param(p: &Value) -> Result<Option<Arc<str>>, RpcError> {
    match p.get("transcript").and_then(Value::as_str) {
        Some(t) if t.chars().count() > MAX_TRANSCRIPT_CHARS => Err(RpcError::invalid("the transcript is too long").with_detail_code("TRANSCRIPT_TOO_LONG")),
        t => Ok(t.map(Arc::from)),
    }
}

/// An edited transcript as lines, each linked to the audio it was heard in.
struct EditedLines {
    /// The stored lines the links were made from; with others they are not valid.
    old: Vec<Segment>,
    new: Vec<Segment>,
}

impl EditedLines {
    fn read(text: &str, old: Vec<Segment>) -> Self {
        let mut new = parse_transcript(text);
        sources::keep_sources(&old, &mut new);
        Self { old, new }
    }

    /// A long transcript is a noticeable amount of work: not on the async threads, and never under the write lock
    /// (which all meetings share).
    async fn read_in_background(text: &Arc<str>, old: Vec<Segment>) -> Result<Self, RpcError> {
        let text = text.clone();
        tokio::task::spawn_blocking(move || Self::read(&text, old)).await.map_err(|e| RpcError::new("INTERNAL", e.to_string()))
    }
}

fn apply_transcript(m: &mut Meeting, lines: Vec<Segment>) {
    m.segments = lines;
    m.transcript_updated_at = Some(now());
    // A running transcription or recording keeps its state (it ends by itself and sets the final one).
    if m.status != "transcribing" && m.status != "recording" {
        m.status = if m.segments.is_empty() { "empty".into() } else { "ready".into() };
    }
    if !m.segments.is_empty() && m.source == "manual" {
        m.source = "transcript".into();
    }
    // A new transcript makes the old summary stale; it is kept until the user generates a new one.
}

fn title_empty() -> RpcError {
    RpcError::invalid("the title cannot be empty").with_detail_code("TITLE_EMPTY")
}

async fn create(ctx: &UiCtx, p: &Value) -> RpcResult {
    let title = clean_line(need(p, "title")?);
    if title.is_empty() {
        return Err(title_empty());
    }
    if title.chars().count() > 200 {
        return Err(RpcError::invalid("the title is too long (200 characters)").with_detail_code("TITLE_TOO_LONG"));
    }
    let t = now();
    let mut m = Meeting {
        id: new_id(),
        title,
        date: parse_date(p).unwrap_or(t),
        participants: p.get("participants").map(clean_list).unwrap_or_default(),
        notes: p.get("notes").and_then(Value::as_str).unwrap_or("").chars().take(50_000).collect(),
        source: "manual".into(),
        status: "empty".into(),
        created_at: t,
        updated_at: t,
        ..Default::default()
    };
    if let Some(pid) = p_str(p, "projectId").filter(|s| !s.is_empty()) {
        check_project(ctx, pid).await?;
        m.project_id = Some(pid.to_string());
    }
    m.calendar_event_id = p_str(p, "calendarEventId").filter(|s| !s.is_empty()).map(|s| s.chars().take(500).collect());
    if let Some(text) = transcript_param(p)? {
        apply_transcript(&mut m, EditedLines::read_in_background(&text, vec![]).await?.new);
    }
    save(ctx, &m).await?;
    changed(ctx, &m, "created");
    Ok(json!({ "meeting": full_view(&m) }))
}

/// Longest action item text kept (a pasted page is not a task).
const MAX_ITEM_CHARS: usize = 500;

fn item_text(v: &Value) -> Option<String> {
    opt_str(v, "text").map(|t| t.chars().take(MAX_ITEM_CHARS).collect::<String>().trim().to_string()).filter(|t| !t.is_empty())
}

/// Strings of a hand-edited list, each point once ("Ship v2", "ship v2" and "• Ship v2" are one decision).
fn edited_list(v: &Value) -> Vec<String> {
    let mut seen: Vec<String> = vec![];
    str_list(v)
        .into_iter()
        .map(|x| x.trim_start_matches(['-', '*', '\u{2022}', ' ']).trim().chars().take(MAX_ITEM_CHARS).collect::<String>())
        .filter(|x| {
            let k = summary_key(x);
            if x.is_empty() || seen.contains(&k) {
                false
            } else {
                seen.push(k);
                true
            }
        })
        .collect()
}

/// One change to one action item, applied to the list as it is stored now (not to a copy a page holds): two tabs or
/// two quick clicks each change their own item and neither undoes the other.
///
/// `{op: "add", text, owner?, due?}`, `{op: "set", id, done?, text?}`, `{op: "remove", id}`.
fn apply_item_op(s: &mut Summary, op: &Value) -> Result<(), RpcError> {
    match p_str(op, "op").unwrap_or("") {
        "add" => {
            let text = item_text(op).ok_or_else(|| RpcError::invalid("the action item is empty").with_detail_code("ITEM_EMPTY"))?;
            let key = summary_key(&text);
            if s.action_items.iter().any(|a| summary_key(&a.text) == key) {
                return Err(RpcError::invalid("this action item is already on the list").with_detail_code("ITEM_DUPLICATE"));
            }
            if s.action_items.len() >= 100 {
                return Err(RpcError::invalid("this meeting has too many action items (100)").with_detail_code("ITEM_LIMIT"));
            }
            s.action_items.push(ActionItem { id: new_id(), text, owner: opt_str(op, "owner"), due: opt_str(op, "due"), done: false, source: Some("user".into()) });
        }
        "set" => {
            let id = need(op, "id")?;
            let a = s.action_items.iter_mut().find(|a| a.id == id).ok_or_else(|| RpcError::invalid("this action item was removed meanwhile").with_detail_code("ITEM_NOT_FOUND"))?;
            if let Some(d) = p_bool(op, "done") {
                a.done = d;
            }
            if let Some(t) = item_text(op) {
                a.text = t;
            }
        }
        // Removing an item that is already gone is what the user wanted: not an error.
        "remove" => {
            let id = need(op, "id")?;
            s.action_items.retain(|a| a.id != id);
        }
        other => return Err(RpcError::invalid(format!("unknown action item change: {other}"))),
    }
    Ok(())
}

async fn update(ctx: &UiCtx, p: &Value) -> RpcResult {
    // Same lock as the live recording's segment writer: an edit saved during a call must not drop the segments
    // that arrived between this load and save.
    let rec = rec::recorder(ctx);
    let id = need(p, "id")?;
    let mut lines: Option<EditedLines> = None;
    let (_w, mut m) = loop {
        let w = rec.write.lock().await;
        let mut m = load(ctx, id).await?;
        // The live transcript grows while recording: replacing it now would drop the lines that arrive meanwhile.
        if p.get("transcript").is_some() && rec::is_active(ctx, &m.id) {
            return Err(RpcError::invalid("this meeting is being recorded; stop the recording first").with_detail_code("MEETING_RECORDING"));
        }
        let Some(text) = transcript_param(p)? else { break (w, m) };
        // The lines are matched without the lock. When the stored ones changed meanwhile, once more with those.
        if lines.as_ref().is_some_and(|l| l.old == m.segments) {
            break (w, m);
        }
        drop(w);
        lines = Some(EditedLines::read_in_background(&text, std::mem::take(&mut m.segments)).await?);
    };
    // read as is: `p_str` treats a blank title as missing, and the change would be dropped without a word
    if let Some(t) = p.get("title").and_then(Value::as_str) {
        let t = clean_line(t);
        if t.is_empty() {
            return Err(title_empty());
        }
        m.title = t.chars().take(200).collect();
        // The recording banner (on every page) shows the new name too.
        rec::retitle(ctx, &m.id, &m.title);
    }
    if let Some(d) = parse_date(p) {
        m.date = d;
    }
    if let Some(v) = p.get("participants") {
        m.participants = clean_list(v);
    }
    if let Some(n) = p.get("notes").and_then(Value::as_str) {
        m.notes = n.chars().take(50_000).collect();
    }
    if p.get("projectId").is_some() {
        match p_str(p, "projectId").filter(|s| !s.is_empty()) {
            Some(pid) => {
                check_project(ctx, pid).await?;
                m.project_id = Some(pid.to_string());
            }
            None => m.project_id = None,
        }
    }
    if let Some(l) = lines {
        apply_transcript(&mut m, l.new);
    }
    let blank = || Summary { source: "manual".into(), generated_at: now(), ..Default::default() };
    if let Some(op) = p.get("actionItem").filter(|v| v.is_object()) {
        let mut s = m.summary.clone().unwrap_or_else(blank);
        apply_item_op(&mut s, op)?;
        m.summary = Some(s);
    }
    // Edits to the summary: lists of strings and action items (text/owner/due/done).
    if let Some(sv) = p.get("summary").filter(|v| v.is_object()) {
        let mut s = m.summary.clone().unwrap_or_else(blank);
        if let Some(o) = sv.get("overview").and_then(Value::as_str) {
            let o: String = o.trim().chars().take(4000).collect();
            s.edited |= o != s.overview;
            s.overview = o;
        }
        if let Some(d) = sv.get("decisions") {
            let d = edited_list(d);
            s.edited |= d != s.decisions;
            s.decisions = d;
        }
        if let Some(r) = sv.get("risks") {
            let r = edited_list(r);
            s.edited |= r != s.risks;
            s.risks = r;
        }
        if let Some(a) = sv.get("actionItems").and_then(Value::as_array) {
            let old_items = s.action_items.clone();
            s.action_items = a
                .iter()
                .filter_map(|x| {
                    let text = item_text(x)?;
                    // An item that is new here (no known id) was typed by the user.
                    let known = opt_str(x, "id").and_then(|id| old_items.iter().find(|o| o.id == id));
                    let source = match known {
                        Some(o) => o.source.clone(),
                        None => opt_str(x, "source").or_else(|| Some("user".into())),
                    };
                    Some(ActionItem { id: opt_str(x, "id").unwrap_or_else(new_id), text, owner: opt_str(x, "owner"), due: opt_str(x, "due"), done: p_bool(x, "done").unwrap_or(false), source })
                })
                .take(100)
                .collect();
        }
        m.summary = Some(s);
    }
    m.updated_at = now();
    save(ctx, &m).await?;
    changed(ctx, &m, "updated");
    Ok(json!({ "meeting": full_view(&m) }))
}

async fn delete(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = need(p, "id")?;
    // Under the write lock: an edit or a summary that is saving right now must not bring the record back.
    let rec = rec::recorder(ctx);
    let w = rec.write.lock().await;
    let mut m = load(ctx, id).await?;
    if rec::is_active(ctx, id) {
        return Err(RpcError::invalid("this meeting is being recorded; stop the recording before deleting it").with_detail_code("MEETING_RECORDING"));
    }
    ctx.deps.store.kv_delete(&kv_key(id)).await?;
    drop(w);
    rec.cancel_summary(id);
    jobs::forget_meeting(ctx, id).await;
    let dir = meetings_dir(ctx).join(id);
    // The transcripts live in the media jobs too (Studio lists them): they go with the meeting.
    if let Ok(hub) = media(ctx) {
        hub.discard_transcriptions_in(&dir).await;
    }
    if dir.is_dir() {
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
    m.updated_at = now();
    changed(ctx, &m, "deleted");
    Ok(json!({ "ok": true }))
}

async fn summarize(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = need(p, "id")?;
    let m = load(ctx, id).await?;
    let language = language_param(p, "language");
    let rec = rec::recorder(ctx);
    // one summary per meeting at a time; `cancelSummary` stops it
    let Some(running) = rec.start_summary(id) else {
        return Err(RpcError::invalid("a summary of this meeting is already being written").with_detail_code("SUMMARY_RUNNING"));
    };
    // refused before any model is asked: that is no job
    target_of(p_str(p, "model"))?;
    if transcript_text(&m).trim().is_empty() {
        return Err(no_transcript());
    }
    let mut job = jobs::SummaryJob::start(ctx, id, p_str(p, "model")).await;
    // the model calls are counted in Usage under "meetings", not as chat (S2-155)
    let usage = pm_types::usage_ctx::UsageCtx { session_id: None, source: "meetings".into() };
    let out = pm_types::usage_ctx::scope(usage, run_summary(ctx, &m, p_str(p, "model"), &language, &running.stop)).await;
    let mut s = match out {
        Ok(s) => s,
        Err(_) if running.stop.is_cancelled() => {
            job.cancelled(ctx).await;
            summary_progress(ctx, id, "cancelled", 0, 0);
            return Err(summary_cancelled());
        }
        Err(e) => {
            job.failed(ctx, &e).await;
            summary_progress(ctx, id, "failed", 0, 0);
            return Err(e);
        }
    };
    job.succeeded(ctx, s.model.clone()).await;
    if running.stop.is_cancelled() {
        // cancelled while the last answer was being read: nothing is saved
        job.cancelled(ctx).await;
        summary_progress(ctx, id, "cancelled", 0, 0);
        return Err(summary_cancelled());
    }
    drop(running);
    // The model call can take minutes: the record is read again under the write lock, so segments recorded and
    // edits saved meanwhile are kept.
    let _w = rec.write.lock().await;
    let saved = async {
        let mut m = load(ctx, id).await?;
        // Only the AI items are replaced: hand-added ones stay and done states carry over (matched by text).
        if let Some(old) = &m.summary {
            s.action_items = merge_regenerated_items(&old.action_items, std::mem::take(&mut s.action_items));
        }
        m.summary = Some(s);
        m.updated_at = now();
        save(ctx, &m).await?;
        Ok::<_, RpcError>(m)
    };
    let m = match saved.await {
        Ok(m) => m,
        Err(e) => {
            job.failed(ctx, &e).await;
            summary_progress(ctx, id, "failed", 0, 0);
            return Err(e);
        }
    };
    summary_progress(ctx, id, "done", 0, 0);
    changed(ctx, &m, "summary");
    Ok(json!({ "meeting": full_view(&m) }))
}

/// `polymind.meetings.cancelSummary {id}`: stop the summary being written for this meeting. `cancelled` is false when
/// none was running (it had finished, or never started).
async fn cancel_summary(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = need(p, "id")?;
    Ok(json!({ "cancelled": rec::recorder(ctx).cancel_summary(id) }))
}

// ------------------------------------------------------------------ export

fn export_markdown(m: &Meeting, project: Option<&str>, with_transcript: bool, loc: &Locale) -> String {
    let mut out = format!("# {}\n\n", m.title);
    out.push_str(&format!("- {}: {}\n", loc.t("Date", "Tarih"), loc.date(m.date)));
    if !m.participants.is_empty() {
        out.push_str(&format!("- {}: {}\n", loc.t("Participants", "Katılımcılar"), m.participants.join(", ")));
    }
    if let Some(p) = project {
        out.push_str(&format!("- {}: {p}\n", loc.t("Project", "Proje")));
    }
    out.push('\n');
    if let Some(s) = &m.summary {
        out.push_str(&format!("## {}\n\n", loc.t("Summary", "Özet")));
        out.push_str(&s.overview);
        out.push_str("\n\n");
        if !s.decisions.is_empty() {
            out.push_str(&format!("## {}\n\n", loc.t("Decisions", "Kararlar")));
            for d in &s.decisions {
                out.push_str(&format!("- {d}\n"));
            }
            out.push('\n');
        }
        if !s.action_items.is_empty() {
            out.push_str(&format!("## {}\n\n", loc.t("Action items", "Yapılacaklar")));
            for a in &s.action_items {
                out.push_str(&format!("- [{}] {}\n", if a.done { "x" } else { " " }, action_line_in(a, loc)));
            }
            out.push('\n');
        }
        if !s.risks.is_empty() {
            out.push_str(&format!("## {}\n\n", loc.t("Risks", "Riskler")));
            for r in &s.risks {
                out.push_str(&format!("- {r}\n"));
            }
            out.push('\n');
        }
    }
    if !m.notes.trim().is_empty() {
        out.push_str(&format!("## {}\n\n", loc.t("Notes", "Notlar")));
        out.push_str(m.notes.trim());
        out.push_str("\n\n");
    }
    if with_transcript && !m.segments.is_empty() {
        out.push_str(&format!("## {}\n\n", loc.t("Transcript", "Döküm")));
        for seg in &m.segments {
            out.push_str(&format!("- {}\n", timeline_line(seg)));
        }
    }
    out
}

/// `YYYY-MM-DD` (UTC) without a date crate.
fn chrono_date(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}")
}

fn file_stem(m: &Meeting, loc: &Locale) -> String {
    // Every letter is lowered (not only ASCII): "İç Toplantı" gives "iç-toplantı", not "İç-toplantı".
    // The Turkish capital İ lowers to a plain i (Unicode would add a combining dot).
    let slug: String = m.title.chars().flat_map(|c| if c == 'İ' { vec!['i'] } else if c.is_alphanumeric() { c.to_lowercase().collect::<Vec<_>>() } else { vec!['-'] }).collect();
    let slug = slug.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
    let slug: String = slug.chars().take(50).collect();
    format!("{}-{}", loc.date(m.date), if slug.is_empty() { loc.t("meeting", "toplanti").to_string() } else { slug })
}

async fn export(ctx: &UiCtx, p: &Value) -> RpcResult {
    let m = load(ctx, need(p, "id")?).await?;
    let loc = Locale::of(p);
    let format = p_str(p, "format").unwrap_or("markdown");
    let with_transcript = p_bool(p, "includeTranscript").unwrap_or(true);
    let names = project_names(ctx).await;
    let project = m.project_id.as_ref().and_then(|id| names.get(id)).map(String::as_str);
    let (text, ext, mime) = match format {
        "markdown" | "md" => (export_markdown(&m, project, with_transcript, &loc), "md", "text/markdown"),
        "txt" | "text" => (m.segments.iter().map(timeline_line).collect::<Vec<_>>().join("\n") + "\n", "txt", "text/plain"),
        "json" => (serde_json::to_string_pretty(&full_view(&m))?, "json", "application/json"),
        other => return Err(RpcError::invalid(format!("unknown export format: {other}"))),
    };
    Ok(json!({ "filename": format!("{}.{ext}", file_stem(&m, &loc)), "mimeType": mime, "text": text, "sizeBytes": text.len() }))
}

// ------------------------------------------------------------------ send to chat

fn actions_message(m: &Meeting, items: &[&ActionItem], project: Option<&str>, loc: &Locale) -> String {
    let mut s = if loc.tr { format!("\"{}\" toplantısının yapılacakları ({}", m.title, loc.date(m.date)) } else { format!("Action items from the meeting \"{}\" ({}", m.title, loc.date(m.date)) };
    if let Some(p) = project {
        s.push_str(&format!(", {} {p}", loc.t("project", "proje")));
    }
    s.push_str("):\n\n");
    for a in items {
        s.push_str(&format!("- [{}] {}\n", if a.done { "x" } else { " " }, action_line_in(a, loc)));
    }
    s
}

async fn send_action_items(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let m = load(ctx, need(p, "id")?).await?;
    let key = need(p, "sessionKey")?;
    let Some(summary) = &m.summary else {
        return Err(RpcError::invalid("this meeting has no action items yet").with_detail_code("NO_ACTION_ITEMS"));
    };
    let wanted = crate::wire::p_str_list(p, "itemIds");
    let items: Vec<&ActionItem> = summary.action_items.iter().filter(|a| wanted.is_empty() && !a.done || wanted.contains(&a.id)).collect();
    if items.is_empty() {
        return Err(RpcError::invalid("there are no open action items to send").with_detail_code("NO_ACTION_ITEMS"));
    }
    let session = ctx.resolve_session(key, None, true).await?;
    let names = project_names(ctx).await;
    let text = actions_message(&m, &items, m.project_id.as_ref().and_then(|id| names.get(id)).map(String::as_str), &Locale::of(p));
    let run_id = new_id();
    let req = crate::send::SendRequest { run_id: run_id.clone(), message: text, attachments: vec![], queue_mode: None, require_idle: false, mentions: vec![] };
    let status = crate::send::send_message(ctx, &session, req, false).await?;
    let agents = ctx.load_agents().await;
    Ok(json!({ "ok": true, "runId": run_id, "status": status.wire(), "sessionKey": ctx.key_of(&session, &agents), "sent": items.len() }))
}

// ------------------------------------------------------------------ transcripts.* (upstream archive protocol)

fn selector_of(id: &str) -> String {
    format!("pm:{id}")
}

fn id_of_selector(p: &Value) -> Result<String, RpcError> {
    let s = need(p, "selector")?;
    s.strip_prefix("pm:").map(str::to_string).ok_or_else(|| RpcError::invalid("unknown transcript selector"))
}

fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let rem = secs.rem_euclid(86_400);
    format!("{}T{:02}:{:02}:{:02}.{:03}Z", chrono_date(ms), rem / 3600, (rem % 3600) / 60, rem % 60, ms.rem_euclid(1000))
}

fn session_summary(m: &Meeting) -> Value {
    let mut v = json!({
        "selector": selector_of(&m.id),
        "sessionId": m.id,
        "title": m.title,
        "providerId": PROVIDER_ID,
        "providerName": "Polymind meetings",
        "source": { "providerId": PROVIDER_ID, "kind": match m.source.as_str() { "recording" => "live-audio", "audio" => "recording-stt", _ => "posthoc-transcript" } },
        "startedAt": iso(m.date),
        "active": matches!(m.status.as_str(), "transcribing" | "recording"),
        "utteranceCount": m.segments.len(),
        "participants": m.participants,
        "hasSummary": m.summary.is_some(),
        "agentId": Value::Null,
        "updatedAt": iso(m.updated_at),
        "lastUtteranceAt": if m.segments.is_empty() { Value::Null } else { json!(iso(m.updated_at)) },
        "activeSubscription": false,
    });
    if let Some(s) = &m.summary {
        v["summarySource"] = json!(s.source);
        v["overview"] = json!(s.overview.chars().take(280).collect::<String>());
    }
    v
}

fn transcripts_get_value(m: &Meeting, include: bool, offset: usize, limit: usize) -> Value {
    let mut v = json!({ "session": session_summary(m), "nextCursor": Value::Null });
    if let Some(s) = &m.summary {
        v["summary"] = json!({
            "generatedAt": iso(s.generated_at), "overview": s.overview, "decisions": s.decisions,
            "actionItems": s.action_items.iter().map(action_line).collect::<Vec<_>>(), "risks": s.risks,
            "participants": m.participants, "source": if s.source == "model" { "model" } else { "heuristic" },
            "markdown": summary_markdown(m, s), "utteranceCount": m.segments.len(),
        });
        if let Some(model) = &s.model {
            v["summary"]["model"] = json!(model);
        }
    }
    if include {
        let end = offset.saturating_add(limit).min(m.segments.len());
        let page: Vec<Value> = m.segments[offset.min(end)..end]
            .iter()
            .map(|seg| {
                let mut u = json!({ "sequence": seg.seq, "id": format!("{}-{}", m.id, seg.seq), "text": seg.text, "final": true });
                if let Some(sp) = &seg.speaker {
                    u["speakerLabel"] = json!(sp);
                    u["speakerId"] = json!(sp.to_lowercase().replace(' ', "-"));
                }
                if let Some(ms) = seg.start_ms {
                    u["startedAt"] = json!(iso(m.date.saturating_add(i64::try_from(ms).unwrap_or(i64::MAX))));
                }
                u
            })
            .collect();
        v["utterances"] = json!(page);
        if end < m.segments.len() {
            v["nextCursor"] = json!(end.to_string());
        }
    }
    v
}

async fn transcripts_list(ctx: &UiCtx, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 200) as usize;
    let offset: usize = p_str(p, "cursor").and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut all = load_all(ctx).await;
    for m in all.iter_mut() {
        reconcile(ctx, m).await;
    }
    let q = p_str(p, "query").map(folded).filter(|s| !s.is_empty());
    all.retain(|m| q.as_ref().map(|q| folded(&m.title).contains(q) || m.segments.iter().any(|s| folded(&s.text).contains(q))).unwrap_or(true));
    all.sort_by_key(|m| std::cmp::Reverse(m.date));
    let end = offset.saturating_add(limit).min(all.len());
    let sessions: Vec<Value> = all[offset.min(end)..end].iter().map(session_summary).collect();
    Ok(json!({ "sessions": sessions, "nextCursor": if end < all.len() { json!(end.to_string()) } else { Value::Null } }))
}

async fn transcripts_get(ctx: &UiCtx, p: &Value) -> RpcResult {
    let mut m = load(ctx, &id_of_selector(p)?).await?;
    reconcile(ctx, &mut m).await;
    let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 100) as usize;
    let offset: usize = p_str(p, "cursor").and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok(transcripts_get_value(&m, p_bool(p, "includeUtterances").unwrap_or(false), offset, limit))
}

async fn transcripts_summarize(ctx: &UiCtx, p: &Value) -> RpcResult {
    let id = id_of_selector(p)?;
    let r = summarize(ctx, &json!({ "id": id, "language": p_str(p, "language").unwrap_or("en") })).await?;
    let _ = r;
    let m = load(ctx, &id).await?;
    Ok(transcripts_get_value(&m, false, 0, 50))
}

async fn transcripts_export(ctx: &UiCtx, p: &Value) -> RpcResult {
    let m = load(ctx, &id_of_selector(p)?).await?;
    let (data, ext, mime) = match p_str(p, "format").unwrap_or("markdown") {
        "jsonl" => {
            let mut s = String::new();
            for seg in &m.segments {
                s.push_str(&serde_json::to_string(&json!({ "sequence": seg.seq, "speaker": seg.speaker, "startMs": seg.start_ms, "text": seg.text }))?);
                s.push('\n');
            }
            (s, "jsonl", "application/x-ndjson")
        }
        _ => (export_markdown(&m, None, true, &Locale::default()), "md", "text/markdown"),
    };
    if data.len() > 4 * 1024 * 1024 {
        return Err(RpcError::invalid("the export is larger than 4 MiB"));
    }
    Ok(json!({
        "selector": selector_of(&m.id), "filename": format!("{}.{ext}", file_stem(&m, &Locale::default())), "mimeType": mime,
        "encoding": "base64", "data": base64::engine::general_purpose::STANDARD.encode(data.as_bytes()), "sizeBytes": data.len(),
    }))
}

async fn transcripts_status(ctx: &UiCtx) -> RpcResult {
    let mut all = load_all(ctx).await;
    all.sort_by_key(|m| std::cmp::Reverse(m.date));
    let active: Vec<Value> = all.iter().filter(|m| matches!(m.status.as_str(), "transcribing" | "recording")).take(100).map(session_summary).collect();
    Ok(json!({
        "enabled": true,
        "providers": [{
            "providerId": PROVIDER_ID, "name": "Polymind meetings", "availability": "enabled",
            "sourceKinds": ["live-audio", "posthoc-transcript", "recording-stt"], "canStart": true, "canStop": true, "canImport": true,
        }],
        "configuredSources": [],
        "active": active,
        "latestTranscript": all.first().map(session_summary).unwrap_or(Value::Null),
        "omitted": { "providers": 0, "configuredSources": 0, "active": 0 },
    }))
}

// ------------------------------------------------------------------ dispatch

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(in_reader_language(ctx, answer(ctx, method, p).await?))
}

async fn answer(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    if method.starts_with("polymind.meetings.record.") {
        return rec::dispatch(ctx, method, p).await;
    }
    Some(match method {
        "polymind.meetings.capabilities" => capabilities(ctx).await,
        "polymind.meetings.list" => list(ctx, p).await,
        "polymind.meetings.get" => get(ctx, p).await,
        "polymind.meetings.create" => create(ctx, p).await,
        "polymind.meetings.update" => update(ctx, p).await,
        "polymind.meetings.delete" => delete(ctx, p).await,
        "polymind.meetings.transcribe" => transcribe(ctx, p).await,
        "polymind.meetings.cancelTranscription" => cancel_transcription(ctx, p).await,
        "polymind.meetings.summarize" => summarize(ctx, p).await,
        "polymind.meetings.cancelSummary" => cancel_summary(ctx, p).await,
        "polymind.meetings.jobs" => jobs::list(ctx, p).await,
        "polymind.meetings.export" => export(ctx, p).await,
        "polymind.meetings.sendActionItems" => send_action_items(ctx, p).await,
        "transcripts.list" => transcripts_list(ctx, p).await,
        "transcripts.get" => transcripts_get(ctx, p).await,
        "transcripts.summarize" => transcripts_summarize(ctx, p).await,
        "transcripts.export" => transcripts_export(ctx, p).await,
        "transcripts.status" => transcripts_status(ctx).await,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_name_the_model_and_never_repeat_the_provider() {
        // S2-209: ours, in both languages
        for (en, tr) in [
            (summary_failed("groq/x", &ProviderError::Auth { message: "SECRET acct 123".into() }).message, "Özet yazılamadı (groq/x: anahtarı kabul edilmedi)"),
            (summary_failed(AUTO_CHOICE, &ProviderError::network("SECRET")).message, "Özet yazılamadı (otomatik seçim: sunucusuna ulaşılamadı)"),
            ("transcription failed (a/b: it returned nothing)".into(), "Yazıya dökme başarısız oldu (a/b: hiçbir şey döndürmedi)"),
            (live_failed("a/b: it failed"), "Canlı olarak hiçbir şey yazıya dökülemedi (a/b: başarısız oldu); ses kaydedildi, kayıt dosyasını yazıya dökebilirsiniz"),
            (format!("{CHUNK_FAILED}a/b: it failed"), "Bir konuşma parçası yazıya dökülemedi: a/b: başarısız oldu"),
        ] {
            assert!(!en.contains("SECRET"), "{en}");
            assert_eq!(failure_text_tr(&en).as_deref(), Some(tr));
        }
        // saved by an older version, with the provider's answer
        let mut m = Meeting::default();
        for (code, text, told) in [
            ("TRANSCRIPTION_FAILED", "authentication failed: SECRET acct 123".to_string(), TRANSCRIPTION_FAILED.to_string()),
            ("LIVE_TRANSCRIPTION_FAILED", live_failed("groq/x: rate limited: SECRET"), live_failed(TRANSCRIPTION_FAILED)),
            ("LIVE_TRANSCRIPTION_FAILED", live_failed("groq/x: it failed"), live_failed("groq/x: it failed")),
            ("NO_SPEECH", "no speech was heard".to_string(), "no speech was heard".to_string()),
        ] {
            m.set_error(code, text);
            assert_eq!(full_view(&m)["error"], told.as_str());
        }
    }

    #[test]
    fn a_recording_by_path_must_be_media_in_a_user_folder() {
        let home = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let roots = vec![home.path().to_path_buf()];
        let wav = home.path().join("call.wav");
        std::fs::write(&wav, b"RIFF\x24\x00\x00\x00WAVEfmt ").unwrap();
        assert_eq!(allowed_audio_source(&wav, &roots).map(|(p, _)| p), std::fs::canonicalize(&wav).ok());
        // the same audio outside the user's folders, in a hidden folder, or reached through `..` from one
        let outside = other.path().join("call.wav");
        std::fs::copy(&wav, &outside).unwrap();
        assert_eq!(allowed_audio_source(&outside, &roots), None);
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        let hidden = home.path().join(".ssh").join("call.wav");
        std::fs::copy(&wav, &hidden).unwrap();
        assert_eq!(allowed_audio_source(&hidden, &roots), None);
        let escape = home.path().join("..").join(other.path().file_name().unwrap()).join("call.wav");
        assert_eq!(allowed_audio_source(&escape, &roots), None);
        // text renamed to .wav, a folder, a missing file and a relative path all get the same "no"
        let text = home.path().join("notes.wav");
        std::fs::write(&text, "root:x:0:0:root:/root:/bin/sh\n").unwrap();
        assert_eq!(allowed_audio_source(&text, &roots), None);
        assert_eq!(allowed_audio_source(home.path(), &roots), None);
        assert_eq!(allowed_audio_source(&home.path().join("missing.wav"), &roots), None);
        assert_eq!(allowed_audio_source(std::path::Path::new("call.wav"), &roots), None);
        #[cfg(unix)]
        {
            assert_eq!(allowed_audio_source(std::path::Path::new("/etc/passwd"), &user_file_roots()), None);
            std::os::unix::fs::symlink(&outside, home.path().join("link.wav")).unwrap();
            assert_eq!(allowed_audio_source(&home.path().join("link.wav"), &roots), None, "a link out of the folder is judged by its target");
        }
    }

    fn line(text: &str, start_ms: Option<u64>, src: Option<&str>) -> Segment {
        Segment { text: text.into(), start_ms, src: src.map(Into::into), ..Default::default() }
    }

    fn texts(m: &Meeting) -> Vec<&str> {
        assert!(m.segments.iter().enumerate().all(|(i, s)| s.seq as usize == i));
        m.segments.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn transcribing_saved_audio_replaces_only_its_own_lines() {
        let rec = |id: &str, offset_ms| AudioRef { id: id.into(), path: format!("/m/{id}/recording.wav"), offset_ms: Some(offset_ms), ..Default::default() };
        let mut m = Meeting { segments: vec![line("typed", None, None), line("first", Some(0), Some("rec-1")), line("second", Some(60_000), Some("rec-2")), line("added later", None, None)], ..Default::default() };
        m.add_audio(rec("rec-1", 0));
        m.add_audio(rec("rec-2", 60_000));
        assert_eq!(m.recordings.len(), 2, "both recordings stay");
        assert_eq!(m.audio.as_ref().map(|a| a.id.as_str()), Some("rec-2"));
        let job = |id: &str, replace_all| Some(JobRef { audio_id: Some(id.into()), replace_all, ..Default::default() });
        m.job = job("rec-2", false);
        apply_outcome(&mut m, Outcome::Text("[00:05] second, better".into()));
        assert_eq!(texts(&m), ["typed", "first", "second, better", "added later"]);
        assert_eq!(m.segments[2].start_ms, Some(65_000), "the time counts from where that recording starts");
        // again, and the other recording: still no copies, nothing lost
        m.job = job("rec-2", false);
        apply_outcome(&mut m, Outcome::Text("second, best".into()));
        m.job = job("rec-1", false);
        apply_outcome(&mut m, Outcome::Text("first, better".into()));
        assert_eq!(texts(&m), ["typed", "first, better", "second, best", "added later"]);
        // a file the user adds replaces the transcript (the page asks first); a failed one changes nothing
        m.job = job("up-1", true);
        apply_outcome(&mut m, Outcome::Failed("TRANSCRIPTION_FAILED", "x".into()));
        assert_eq!(m.segments.len(), 4);
        m.job = job("up-1", true);
        apply_outcome(&mut m, Outcome::Text("from the file".into()));
        assert_eq!(texts(&m), ["from the file"]);
        // the server's own fields stay on the server
        let v = full_view(&m).to_string();
        assert!(!v.contains("/m/") && !v.contains("\"src\"") && v.contains("recordings"), "{v}");
    }

    #[test]
    fn hand_edits_keep_the_link_to_the_audio() {
        let old = vec![
            line("Hello and welcome to the weekly call", Some(1_200), Some("rec-1")),
            line("We ship the new version on Friday", Some(4_700), Some("rec-1")),
            line("Yes", Some(9_100), Some("rec-1")),
            line("typed note", None, None),
        ];
        let edit = |text: &str| {
            let mut m = Meeting { segments: old.clone(), ..Default::default() };
            let lines = EditedLines::read(text, m.segments.clone());
            apply_transcript(&mut m, lines.new);
            m
        };
        let srcs = |m: &Meeting| m.segments.iter().map(|s| s.src.is_some()).collect::<Vec<_>>();
        // one word corrected, saved with and without times
        let mut m = edit("[00:01] Hello and welcome to the weekly call\n[00:04] We ship the new version on Monday\n[00:09] Yes\ntyped note");
        assert_eq!(srcs(&m), [true, true, true, false]);
        assert_eq!(m.segments[1].start_ms, Some(4_700), "the exact time stays");
        assert_eq!(srcs(&edit("Hello and welcome to the weekly call\n\nWe ship the new version on Monday\n\nYes\n\ntyped note")), [true, true, true, false]);
        // a line of the user's own between them, and a deleted one
        let n = edit("[00:01] Hello and welcome to the weekly call\nremember the milk\n[00:09] Yes\ntyped note");
        assert_eq!(srcs(&n), [true, false, true, false]);
        // text that has nothing to do with the old one is the user's
        assert_eq!(srcs(&edit("Something else entirely.")), [false]);
        // transcribing the audio again replaces its lines, the typed one stays, nothing is there twice
        m.job = Some(JobRef { audio_id: Some("rec-1".into()), ..Default::default() });
        apply_outcome(&mut m, Outcome::Text("all of it, heard again".into()));
        assert_eq!(texts(&m), ["all of it, heard again", "typed note"]);
    }

    #[test]
    fn a_file_without_a_known_ending_gets_the_one_of_its_content() {
        let name = |n: &str, head: &[u8]| media_file_name(n.into(), head);
        assert_eq!(name("call.wav", b"\x01\x02").as_deref(), Some("call.wav"));
        assert_eq!(name("Yeni kayıt", b"RIFF\x24\0\0\0WAVEfmt ").as_deref(), Some("Yeni kayıt.wav"));
        assert_eq!(name("call.bin", b"OggS\0\x02").as_deref(), Some("call.bin.ogg"));
        assert_eq!(name("call", b"caff\0\x01").as_deref(), Some("call.caf"));
        assert_eq!(name("call.bin", b"\x01\x02\x03"), None);
    }

    #[test]
    fn refused_audio_is_worded_in_the_language_of_the_window() {
        let refused = |code: &'static str, tr| {
            let e = transcribe_refused(pm_media::GenerateError::Invalid(pm_media::InvalidRequest { code, message: "english".into() }), tr);
            (e.message, e.details.unwrap()["code"].as_str().unwrap().to_string())
        };
        assert_eq!(refused("no_speech", false), ("english".into(), "NO_SPEECH".into()));
        assert_eq!(refused("no_speech", true), ("konuşma bulunamadı: kayıt sessiz".into(), "NO_SPEECH".into()));
        assert_eq!(refused("input_not_audio", false), ("this file is not audio or video".into(), "NOT_AUDIO".into()));
        assert_eq!(refused("input_not_audio", true), ("bu dosya ses ya da video değil".into(), "NOT_AUDIO".into()));
    }

    #[test]
    fn a_record_from_before_audio_had_ids_keeps_its_lines() {
        let mut m: Meeting = serde_json::from_value(json!({ "id": "m", "segments": [{ "seq": 0, "text": "old" }], "audio": { "path": "/m/rec-1/recording.wav", "name": "recording.wav", "size": 3 } })).unwrap();
        let key = m.audio.as_ref().unwrap().key().to_string();
        m.job = Some(JobRef { audio_id: Some(key), ..Default::default() });
        apply_outcome(&mut m, Outcome::Text("new".into()));
        assert_eq!(texts(&m), ["old", "new"]);
        m.add_audio(AudioRef { id: "rec-2".into(), path: "/m/rec-2/recording.wav".into(), ..Default::default() });
        assert_eq!(m.recordings.len(), 2);
    }

    #[test]
    fn copies_of_replaced_files_go_and_recordings_stay() {
        let a = |id: &str| AudioRef { id: id.into(), path: format!("/m/{id}/a.wav"), ..Default::default() };
        let mut m = Meeting::default();
        m.add_audio(a("rec-1"));
        assert!(replace_upload(&mut m, a("up-1")).is_empty());
        m.segments = vec![line("x", None, Some("up-1"))];
        assert!(replace_upload(&mut m, a("up-2")).is_empty(), "the transcript came from up-1");
        m.segments = vec![line("y", None, Some("up-2"))];
        let gone: Vec<String> = replace_upload(&mut m, a("up-3")).into_iter().map(|x| x.id).collect();
        assert_eq!(gone, ["up-1"]);
        assert_eq!(m.recordings.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["rec-1", "up-2", "up-3"]);
    }

    #[test]
    fn one_line_texts_and_language_codes_are_cleaned() {
        assert_eq!(clean_line("  Weekly\n\u{202E}sync\0\u{200B}  now "), "Weekly sync now");
        assert_eq!(clean_line("Aile 👨\u{200D}👩\u{200D}👧 İş"), "Aile 👨\u{200D}👩\u{200D}👧 İş");
        for nothing in ["\u{202E}\n", "\u{3164}", "\u{200D}\u{FE0F}", "\u{0301}"] {
            assert_eq!(clean_line(nothing), "", "{nothing:?}");
        }
        assert_eq!(clean_line("a \u{2060} b\u{E0041}\u{AD}c"), "a bc");
        assert_eq!(clean_list(&json!(["Ay\u{202E}se", "Ayse", "\u{200B}"])), ["Ayse"]);
        for (given, want) in [("tr", "tr"), ("pt-BR", "pt-BR"), ("\u{202E}<script>", "en"), ("", "en"), ("turkish", "en")] {
            assert_eq!(language_param(&json!({ "language": given }), "language"), want, "{given}");
        }
    }

    #[test]
    fn plain_paragraphs_become_segments_without_speakers() {
        let segs = parse_transcript("We reviewed the launch plan. The date is fixed.\n\nSecond paragraph here.");
        assert_eq!(segs.len(), 2);
        assert!(segs.iter().all(|s| s.speaker.is_none() && s.start_ms.is_none()));
        assert_eq!(segs[1].text, "Second paragraph here.");
    }

    #[test]
    fn timestamps_and_speakers_are_optional_but_understood() {
        let segs = parse_transcript("[00:12] Ayse: Merhaba herkese.\n01:05:03 Can: Basliyoruz\nWe can note this: later.");
        assert_eq!(segs[0].start_ms, Some(12_000));
        assert_eq!(segs[0].speaker.as_deref(), Some("Ayse"));
        assert_eq!(segs[0].text, "Merhaba herkese.");
        assert_eq!(segs[1].start_ms, Some(3_903_000));
        assert_eq!(segs[1].speaker.as_deref(), Some("Can"));
        // "We can note this" is not a name (4 words, but it is a sentence start) - still only a speaker if short.
        assert_eq!(segs.len(), 3);
    }

    #[test]
    fn long_blob_is_split_on_sentences() {
        let blob = "This is a sentence. ".repeat(200);
        let segs = parse_transcript(&blob);
        assert!(segs.len() > 3);
        assert!(segs.iter().all(|s| s.text.chars().count() <= 600));
        assert!(segs.iter().enumerate().all(|(i, s)| s.seq as usize == i));
    }

    #[test]
    fn vtt_and_srt_cues_keep_their_start_time() {
        let vtt = "WEBVTT\n\n00:00:01.500 --> 00:00:03.000\n<v Deniz>Hello there</v>\n\n00:00:04.000 --> 00:00:05.000\nSecond cue\n";
        let segs = parse_transcript(vtt);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].start_ms, Some(1500));
        assert_eq!(segs[0].speaker.as_deref(), Some("Deniz"));
        assert_eq!(segs[0].text, "Hello there");
        let srt = "1\n00:00:02,000 --> 00:00:04,000\nHi\n\n2\n00:00:05,250 --> 00:00:06,000\nBye\n";
        let segs = parse_transcript(srt);
        assert_eq!(segs[1].start_ms, Some(5250));
    }

    #[test]
    fn summary_json_is_read_even_with_fences_and_alternate_keys() {
        let reply = "Sure!\n```json\n{\"overview\":\"We shipped.\",\"decisions\":[\"Ship Friday\"],\"actionItems\":[{\"text\":\"Write notes\",\"owner\":\"Ayse\",\"due\":null},\"Call vendor\"],\"risks\":[]}\n```";
        let s = summary_from_json(&extract_json(reply).unwrap()).unwrap();
        assert_eq!(s.overview, "We shipped.");
        assert_eq!(s.decisions, vec!["Ship Friday"]);
        assert_eq!(s.action_items.len(), 2);
        assert_eq!(s.action_items[0].owner.as_deref(), Some("Ayse"));
        assert_eq!(s.action_items[0].due, None);
        assert!(summary_from_json(&json!({ "decisions": [] })).is_none());
        assert!(extract_json("no json at all").is_none());
    }

    #[test]
    fn summary_items_are_listed_once() {
        let mut s = summary_from_json(&json!({
            "overview": "o",
            "decisions": ["Decision: we drop the legacy endpoint.", "We drop the legacy endpoint", "Ship on Friday"],
            "actionItems": ["You: I will send the updated checklist to Can.", "I will send the updated checklist to Can", "Book the room"],
            "risks": ["We drop the legacy endpoint.", "Vendor may be late", "vendor may be late!"],
        }))
        .unwrap();
        dedupe_summary(&mut s);
        assert_eq!(s.decisions, vec!["Decision: we drop the legacy endpoint.", "Ship on Friday"]);
        assert_eq!(s.action_items.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), vec!["You: I will send the updated checklist to Can.", "Book the room"]);
        assert_eq!(s.risks, vec!["Vendor may be late"]);
    }

    #[test]
    fn heuristic_fallback_lifts_explicit_lines() {
        let m = Meeting { title: "t".into(), segments: parse_transcript("We decided to ship on Friday.\n\nAyse: Action item: send the deck to Can."), ..Default::default() };
        let s = heuristic_summary(&m, "");
        assert_eq!(s.source, "heuristic");
        assert_eq!(s.decisions.len(), 1);
        assert_eq!(s.action_items.len(), 1);
    }

    #[test]
    fn dates_format_as_iso() {
        assert_eq!(chrono_date(0), "1970-01-01");
        assert_eq!(chrono_date(1_766_275_200_000), "2025-12-21");
        assert_eq!(iso(1_766_275_200_123), "2025-12-21T00:00:00.123Z");
    }

    #[test]
    fn markdown_export_contains_every_part() {
        let mut m = Meeting { title: "Weekly sync".into(), date: 1_766_275_200_000, participants: vec!["Ayse".into(), "Can".into()], notes: "Bring slides".into(), ..Default::default() };
        m.segments = parse_transcript("[00:10] Ayse: Hello");
        m.summary = Some(Summary {
            overview: "A quick sync.".into(),
            decisions: vec!["Ship".into()],
            action_items: vec![ActionItem { id: "1".into(), text: "Send deck".into(), owner: Some("Can".into()), due: Some("Friday".into()), done: false, source: None }],
            risks: vec!["Late".into()],
            source: "model".into(),
            ..Default::default()
        });
        let md = export_markdown(&m, Some("acme-api"), true, &Locale::default());
        for needle in ["# Weekly sync", "2025-12-21", "Ayse, Can", "Project: acme-api", "A quick sync.", "- Ship", "- [ ] Send deck (owner: Can) (due: Friday)", "- Late", "Bring slides", "[00:10] Ayse: Hello"] {
            assert!(md.contains(needle), "missing {needle:?} in\n{md}");
        }
    }

    #[test]
    fn regenerate_keeps_user_items_and_done_states() {
        let item = |id: &str, text: &str, done: bool, source: Option<&str>| ActionItem { id: id.into(), text: text.into(), done, source: source.map(Into::into), ..Default::default() };
        let old = vec![item("1", "Send deck", true, Some("ai")), item("2", "Call vendor", false, Some("ai")), item("3", "Manual item", false, Some("user")), item("4", "Old legacy", false, None)];
        let new = vec![item("n1", "send deck", false, Some("ai")), item("n2", "Book room", false, Some("ai"))];
        let merged = merge_regenerated_items(&old, new);
        let texts: Vec<&str> = merged.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["send deck", "Book room", "Manual item"]);
        assert!(merged[0].done, "done state carries over");
        assert!(!merged.iter().any(|a| a.text == "Call vendor"), "stale AI items are replaced");
    }

    #[test]
    fn odd_timestamps_never_panic() {
        // A multi-byte letter after the dot used to be sliced in the middle.
        assert_eq!(parse_clock("00:12.éé"), None);
        assert_eq!(parse_clock("00:12.5"), Some(12_500));
        let segs = parse_transcript("[00:12.ğü] Ayse: merhaba\n00:12.ş Can: selam");
        assert!(!segs.is_empty());
        assert!(segs.iter().all(|s| s.start_ms.is_none()));
    }

    #[test]
    fn huge_unpunctuated_text_is_chunked_quickly() {
        let blob = "kelime ".repeat(200_000);
        let t = std::time::Instant::now();
        let chunks = chunk_sentences(&blob, CHUNK_CHARS);
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "took {:?}", t.elapsed());
        assert!(chunks.iter().all(|c| c.chars().count() <= CHUNK_CHARS));
        assert!(chunks.len() >= blob.chars().count() / CHUNK_CHARS);
    }

    #[test]
    fn out_of_range_pages_and_dates_are_safe() {
        let m = Meeting { id: "m".into(), segments: parse_transcript("a\n\nb"), ..Default::default() };
        let v = transcripts_get_value(&m, true, usize::MAX, 50);
        assert_eq!(v["utterances"].as_array().map(Vec::len), Some(0));
        assert!(parse_date(&json!({ "date": 1e300 })).is_none());
        assert_eq!(parse_date(&json!({ "date": 1_766_275_200_000i64 })), Some(1_766_275_200_000));
    }

    #[test]
    fn safe_names_never_escape_the_folder() {
        assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_file_name("C:\\x\\a b.mp3"), "a b.mp3");
        assert_eq!(safe_file_name("..."), "recording");
    }

    #[test]
    fn summary_json_is_found_among_braces_in_chatter() {
        let reply = "Here is {the} summary:\n{\"overview\":\"Done.\",\"decisions\":[],\"actionItems\":[],\"risks\":[]}\nTemplate: {x}";
        let v = extract_json(reply).unwrap();
        assert_eq!(v["overview"], "Done.");
        assert!(summary_from_json(&v).is_some());
        assert!(extract_json("{not json} and {also not}").is_none());
    }

    #[test]
    fn error_code_travels_with_the_error_and_is_omitted_when_clear() {
        let mut m = Meeting::default();
        m.set_error("NO_SPEECH", "no speech was heard");
        let v = full_view(&m);
        assert_eq!(v["errorCode"], "NO_SPEECH");
        assert_eq!(v["error"], "no speech was heard");
        m.clear_error();
        let v = full_view(&m);
        assert!(v.get("errorCode").is_none() && v["error"].is_null());
        // Records saved before the field existed still load.
        let old: Meeting = serde_json::from_value(json!({ "id": "x", "error": "boom" })).unwrap();
        assert_eq!((old.error.as_deref(), old.error_code), (Some("boom"), None));
    }

    #[test]
    fn utterance_times_never_overflow() {
        let m = Meeting { id: "m".into(), date: MAX_DATE_MS, segments: vec![Segment { seq: 0, start_ms: Some(u64::MAX), speaker: None, text: "x".into(), src: None }], ..Default::default() };
        let v = transcripts_get_value(&m, true, 0, 10);
        assert!(v["utterances"][0]["startedAt"].as_str().is_some());
    }

    fn model(provider: &str, id: &str, pricing: Pricing, free: bool) -> ModelInfo {
        let mut m: ModelInfo = serde_json::from_value(json!({ "id": id, "provider": provider, "displayName": id })).unwrap();
        m.pricing = pricing;
        m.free = free;
        m
    }

    #[test]
    fn automatic_summaries_never_use_a_subscription() {
        let models = vec![
            model("claude-cli", "opus", Pricing::Subscription, true),
            model("codex-cli", "gpt", Pricing::Free, true),
            model("groq", "llama", Pricing::Free, true),
        ];
        let auto = summary_prefs(&models, &target_of(None).unwrap());
        assert!(auto.ignore.contains(&"claude-cli".to_string()) && auto.ignore.contains(&"codex-cli".to_string()), "{:?}", auto.ignore);
        assert!(!auto.ignore.contains(&"groq".to_string()));
        // Picked by hand: that subscription is allowed, the others stay out of the fallbacks.
        let picked = summary_prefs(&models, &target_of(Some("claude-cli/opus")).unwrap());
        assert!(!picked.ignore.contains(&"claude-cli".to_string()));
        assert!(picked.ignore.contains(&"codex-cli".to_string()));
    }

    #[test]
    fn labels_and_sentences_are_not_speakers() {
        for line in ["Second paragraph: risk of delay.", "Karar: v2 cuma çıkıyor", "Action item: send the deck", "Agenda: launch", "Decision: ship"] {
            assert_eq!(split_speaker(line).0, None, "{line}");
        }
        for (line, who) in [("Ayşe Yılmaz: merhaba", "Ayşe Yılmaz"), ("Can: tamam", "Can"), ("Ludwig van Beethoven: hello", "Ludwig van Beethoven"), ("محمد: سنرسل", "محمد")] {
            assert_eq!(split_speaker(line).0.as_deref(), Some(who), "{line}");
        }
        // the colon stays in a plain sentence
        let segs = parse_transcript("Second paragraph: risk of delay.");
        assert_eq!(segs[0].text, "Second paragraph: risk of delay.");
    }

    #[test]
    fn exports_use_the_local_date_and_the_ui_language() {
        // 2026-12-22 22:30 UTC is 23 Dec 01:30 in Istanbul (UTC+3).
        let m = Meeting { title: "İç Toplantı".into(), date: 1_798_000_000_000 - (1_798_000_000_000 % 86_400_000) + 22 * 3_600_000 + 30 * 60_000, ..Default::default() };
        let utc = Locale::default();
        let ist = Locale::of(&json!({ "language": "tr", "tzOffsetMinutes": 180 }));
        let d_utc = utc.date(m.date);
        let d_ist = ist.date(m.date);
        assert_ne!(d_utc, d_ist, "the Istanbul date is the next day");
        assert!(file_stem(&m, &ist).starts_with(&d_ist));
        assert!(file_stem(&m, &ist).ends_with("iç-toplantı"), "{}", file_stem(&m, &ist));
        let mut m2 = m.clone();
        m2.summary = Some(Summary { overview: "o".into(), decisions: vec!["d".into()], action_items: vec![ActionItem { id: "1".into(), text: "t".into(), owner: Some("Can".into()), ..Default::default() }], risks: vec!["r".into()], ..Default::default() });
        let md = export_markdown(&m2, None, true, &ist);
        for needle in ["- Tarih:", "## Özet", "## Kararlar", "## Yapılacaklar", "## Riskler", "(sorumlu: Can)"] {
            assert!(md.contains(needle), "missing {needle:?} in\n{md}");
        }
        let items: Vec<&ActionItem> = m2.summary.as_ref().unwrap().action_items.iter().collect();
        assert!(actions_message(&m2, &items, None, &ist).contains("toplantısının yapılacakları"));
        // out-of-range offsets are ignored
        assert_eq!(Locale::of(&json!({ "tzOffsetMinutes": 99_999 })).offset_min, 0);
    }

    #[test]
    fn item_changes_apply_to_the_stored_list() {
        let mut s = Summary::default();
        apply_item_op(&mut s, &json!({ "op": "add", "text": "Book the venue ✅" })).unwrap();
        apply_item_op(&mut s, &json!({ "op": "add", "text": "Send deck" })).unwrap();
        // the same item again (case, punctuation, a name in front) is refused
        assert_eq!(apply_item_op(&mut s, &json!({ "op": "add", "text": "book the venue" })).unwrap_err().details.unwrap()["code"], "ITEM_DUPLICATE");
        assert_eq!(apply_item_op(&mut s, &json!({ "op": "add", "text": "Deniz: Send deck." })).unwrap_err().details.unwrap()["code"], "ITEM_DUPLICATE");
        let (a, b) = (s.action_items[0].id.clone(), s.action_items[1].id.clone());
        // two "tabs" tick different items: both stay ticked
        apply_item_op(&mut s, &json!({ "op": "set", "id": a, "done": true })).unwrap();
        apply_item_op(&mut s, &json!({ "op": "set", "id": b, "done": true })).unwrap();
        assert!(s.action_items.iter().all(|x| x.done));
        apply_item_op(&mut s, &json!({ "op": "remove", "id": a })).unwrap();
        apply_item_op(&mut s, &json!({ "op": "remove", "id": a })).unwrap();
        assert_eq!(s.action_items.len(), 1);
        assert!(apply_item_op(&mut s, &json!({ "op": "set", "id": "gone", "done": true })).is_err());
        // a pasted page is cut to a task-sized text
        apply_item_op(&mut s, &json!({ "op": "add", "text": "x".repeat(20_000) })).unwrap();
        assert_eq!(s.action_items.last().unwrap().text.chars().count(), MAX_ITEM_CHARS);
        assert_eq!(edited_list(&json!(["Ship v2", "ship v2", "• Ship v2", "Other"])), vec!["Ship v2", "Other"]);
    }

    #[test]
    fn only_audio_like_files_are_sent_for_transcription() {
        assert!(looks_like_media(b"RIFF\0\0\0\0WAVEfmt "));
        assert!(looks_like_media(b"ID3\x04\0"));
        assert!(looks_like_media(&[0x1A, 0x45, 0xDF, 0xA3, 1, 2]));
        assert!(looks_like_media(&[0, 0, 0, 0x20, b'f', b't', b'y', b'p', b'M', b'4', b'A', b' ', 0]));
        assert!(!looks_like_media(b"this is just text\n"));
        assert!(!looks_like_media(b""));
        assert!(!looks_like_media(&[0x89, b'P', b'N', b'G', 0, 0]));
        // text cut in the middle of a letter is still text
        let tr = "çğıöşü".repeat(20);
        assert!(!looks_like_media(&tr.as_bytes()[..63]));
    }

    #[test]
    fn heuristic_fallback_finds_risks_and_skips_opinions() {
        let m = Meeting { segments: parse_transcript("We should be fine.\n\nThe vendor might delay the launch, that is a risk.\n\nCan: I will send the deck."), ..Default::default() };
        let s = heuristic_summary(&m, "");
        assert_eq!(s.action_items.len(), 1, "{:?}", s.action_items);
        assert_eq!(s.risks.len(), 1);
    }

    #[test]
    fn model_target_parses_provider_slash_model() {
        assert!(matches!(target_of(None).unwrap(), RouteTarget::Auto { .. }));
        assert!(matches!(target_of(Some("auto")).unwrap(), RouteTarget::Auto { .. }));
        assert!(matches!(target_of(Some("groq/llama-3.3-70b")).unwrap(), RouteTarget::Model { .. }));
    }
}
