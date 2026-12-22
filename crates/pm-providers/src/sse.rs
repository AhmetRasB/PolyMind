//! Incremental SSE and NDJSON line framing.

/// One dispatched SSE event.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental Server-Sent-Events parser. Handles chunk boundaries anywhere
/// (including inside UTF-8 sequences), CRLF/LF/CR line endings, multi-line
/// `data:`, comments (`:`), and ignores `id:` / `retry:`.
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    /// Bytes of `buf` already scanned for a line end, so a very long line that arrives in
    /// many chunks (inline images, big tool arguments) is not rescanned from the start.
    scanned: usize,
    event: Option<String>,
    data: Vec<String>,
    has_data: bool,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes, get back every event completed by them.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut i = self.scanned.min(self.buf.len());
        while i < self.buf.len() {
            let b = self.buf[i];
            if b == b'\n' || b == b'\r' {
                // A lone '\r' at the very end might be the first half of CRLF: wait.
                if b == b'\r' && i + 1 >= self.buf.len() {
                    break;
                }
                let line = self.buf[start..i].to_vec();
                i += if b == b'\r' && self.buf[i + 1] == b'\n' { 2 } else { 1 };
                start = i;
                self.line(&line, &mut out);
            } else {
                i += 1;
            }
        }
        self.buf.drain(..start);
        self.scanned = i - start;
        out
    }

    /// Flush at end of stream.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        self.scanned = 0;
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            // `push` holds back a trailing lone '\r' (possible first half of CRLF): at the end of
            // the stream it is just a line terminator and must not end up in the field value.
            let mut line = std::mem::take(&mut self.buf);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            self.line(&line, &mut out);
        }
        self.dispatch(&mut out);
        out
    }

    fn line(&mut self, raw: &[u8], out: &mut Vec<SseEvent>) {
        if raw.is_empty() {
            self.dispatch(out);
            return;
        }
        if raw[0] == b':' {
            return;
        }
        let line = String::from_utf8_lossy(raw);
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line.as_ref(), ""),
        };
        match field {
            "data" => {
                self.data.push(value.to_string());
                self.has_data = true;
            }
            "event" => self.event = Some(value.to_string()),
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        if self.has_data {
            out.push(SseEvent { event: self.event.take(), data: self.data.join("\n") });
        }
        self.event = None;
        self.data.clear();
        self.has_data = false;
    }
}

/// Splits a byte stream into lines: non-empty ones (NDJSON / JSONL), or all of them
/// for plain text ([`LineBuffer::keeping_blank`]).
#[derive(Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
    /// Bytes of `buf` known to hold no line end (see `SseParser::scanned`).
    scanned: usize,
    keep_blank: bool,
}

impl LineBuffer {
    pub fn new() -> Self {
        Self::default()
    }
    /// Plain text: blank lines and leading spaces are kept.
    pub fn keeping_blank() -> Self {
        Self { keep_blank: true, ..Self::default() }
    }
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut i = self.scanned.min(self.buf.len());
        while let Some(p) = self.buf[i..].iter().position(|b| *b == b'\n') {
            let end = i + p;
            let s = String::from_utf8_lossy(&self.buf[start..end]);
            let s = s.trim_end_matches('\r');
            if self.keep_blank || !s.trim().is_empty() {
                out.push(s.to_string());
            }
            start = end + 1;
            i = start;
        }
        self.buf.drain(..start);
        self.scanned = self.buf.len();
        out
    }
    pub fn finish(&mut self) -> Vec<String> {
        self.scanned = 0;
        let rest = std::mem::take(&mut self.buf);
        let s = String::from_utf8_lossy(&rest);
        if s.trim().is_empty() {
            vec![]
        } else if self.keep_blank {
            vec![s.trim_end_matches('\r').to_string()]
        } else {
            vec![s.trim().to_string()]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_and_split_chunks() {
        let mut p = SseParser::new();
        let mut evs = p.push(b"data: {\"a\":1}\n\nda");
        evs.extend(p.push(b"ta: [DONE]\n\n"));
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].data, "{\"a\":1}");
        assert_eq!(evs[1].data, "[DONE]");
    }

    #[test]
    fn crlf_multiline_comments_event() {
        let mut p = SseParser::new();
        let evs = p.push(b": keepalive\r\nevent: message_start\r\ndata: line1\r\ndata: line2\r\n\r\n");
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].event.as_deref(), Some("message_start"));
        assert_eq!(evs[0].data, "line1\nline2");
    }

    #[test]
    fn crlf_split_across_chunks_and_utf8() {
        let mut p = SseParser::new();
        let s = "data: héllo\r\n\r\n".as_bytes().to_vec();
        let mut evs = Vec::new();
        for b in s.chunks(1) {
            evs.extend(p.push(b));
        }
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].data, "héllo");
    }

    #[test]
    fn finish_flushes() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: x").is_empty());
        let evs = p.finish();
        assert_eq!(evs[0].data, "x");
    }

    #[test]
    fn finish_drops_trailing_cr() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: x\r").is_empty());
        let evs = p.finish();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].data, "x");
    }

    #[test]
    fn long_line_in_many_chunks() {
        // a multi-megabyte data line split into small chunks gives the same result as one push
        let payload = "A".repeat(3_000_000);
        let wire = format!("data: {payload}\r\n\r\ndata: tail\n\n");
        let mut p = SseParser::new();
        let mut evs = Vec::new();
        for c in wire.as_bytes().chunks(1024) {
            evs.extend(p.push(c));
        }
        evs.extend(p.finish());
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].data.len(), 3_000_000);
        assert_eq!(evs[1].data, "tail");

        let mut l = LineBuffer::new();
        let mut lines = Vec::new();
        for c in format!("{payload}\r\n{{}}\nlast").as_bytes().chunks(1000) {
            lines.extend(l.push(c));
        }
        lines.extend(l.finish());
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), 3_000_000);
        assert_eq!(lines[1], "{}");
        assert_eq!(lines[2], "last");
    }

    #[test]
    fn cr_only_line_ends_split_across_chunks() {
        let mut p = SseParser::new();
        let mut evs = p.push(b"data: a\r");
        evs.extend(p.push(b"\rdata: b\r\r"));
        evs.extend(p.finish());
        assert_eq!(evs.iter().map(|e| e.data.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
    }

    #[test]
    fn ndjson_lines() {
        let mut l = LineBuffer::new();
        let mut v = l.push(b"{\"a\":1}\n{\"b\"");
        v.extend(l.push(b":2}\r\n\n"));
        assert_eq!(v, vec!["{\"a\":1}", "{\"b\":2}"]);
        assert!(l.finish().is_empty());
    }
}
