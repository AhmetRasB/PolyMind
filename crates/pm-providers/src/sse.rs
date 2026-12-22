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
        let mut i = 0usize;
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
        out
    }

    /// Flush at end of stream.
    pub fn finish(&mut self) -> Vec<SseEvent> {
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

/// Splits a byte stream into non-empty lines (NDJSON / JSONL).
#[derive(Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
}

impl LineBuffer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let s = String::from_utf8_lossy(&line);
            let s = s.trim_end_matches(['\n', '\r']);
            if !s.trim().is_empty() {
                out.push(s.to_string());
            }
        }
        out
    }
    pub fn finish(&mut self) -> Vec<String> {
        let rest = std::mem::take(&mut self.buf);
        let s = String::from_utf8_lossy(&rest);
        let s = s.trim();
        if s.is_empty() {
            vec![]
        } else {
            vec![s.to_string()]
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
    fn ndjson_lines() {
        let mut l = LineBuffer::new();
        let mut v = l.push(b"{\"a\":1}\n{\"b\"");
        v.extend(l.push(b":2}\r\n\n"));
        assert_eq!(v, vec!["{\"a\":1}", "{\"b\":2}"]);
        assert!(l.finish().is_empty());
    }
}
