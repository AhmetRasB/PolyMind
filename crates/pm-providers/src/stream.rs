//! Generic streaming driver: bytes -> frames (SSE / NDJSON) -> provider
//! `Decoder` -> `StreamEvent`s, with idle timeout, cancellation and the
//! "exactly one Done" guarantee.

use futures::StreamExt;
use pm_types::{CancellationToken, ChatStream, ProviderError, StopReason, StreamEvent};

use crate::http::{map_reqwest_err, STREAM_IDLE_TIMEOUT};
use crate::sse::{LineBuffer, SseParser};

/// One logical frame from the wire.
#[derive(Debug, Clone)]
pub struct Frame {
    pub event: Option<String>,
    pub data: String,
}

/// Provider specific translation of frames into stream events.
pub trait Decoder: Send + 'static {
    /// Handle one frame. May emit `Done`.
    fn frame(&mut self, f: Frame) -> Result<Vec<StreamEvent>, ProviderError>;
    /// The wire ended. Flush pending state; should emit `Done` if not yet emitted
    /// (the driver adds one if you forget).
    fn finish(&mut self) -> Vec<StreamEvent>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    Sse,
    /// One JSON value per line; blank lines are skipped.
    Ndjson,
    /// Plain text lines; blank lines are kept.
    Lines,
}

/// Synchronous pipeline, also used by unit tests to replay fixtures.
pub struct Pipeline<D: Decoder> {
    framing: Framing,
    sse: SseParser,
    lines: LineBuffer,
    decoder: D,
    done: bool,
}

impl<D: Decoder> Pipeline<D> {
    pub fn new(framing: Framing, decoder: D) -> Self {
        let lines = if framing == Framing::Lines { LineBuffer::keeping_blank() } else { LineBuffer::new() };
        Self { framing, sse: SseParser::new(), lines, decoder, done: false }
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    fn handle(&mut self, frames: Vec<Frame>) -> Result<Vec<StreamEvent>, ProviderError> {
        let mut out = Vec::new();
        for f in frames {
            if self.done {
                break;
            }
            for ev in self.decoder.frame(f)? {
                if self.done {
                    break;
                }
                if matches!(ev, StreamEvent::Done { .. }) {
                    self.done = true;
                }
                out.push(ev);
            }
        }
        Ok(out)
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<StreamEvent>, ProviderError> {
        if self.done {
            return Ok(vec![]);
        }
        let frames: Vec<Frame> = match self.framing {
            Framing::Sse => self.sse.push(chunk).into_iter().map(|e| Frame { event: e.event, data: e.data }).collect(),
            Framing::Ndjson | Framing::Lines => self.lines.push(chunk).into_iter().map(|l| Frame { event: None, data: l }).collect(),
        };
        self.handle(frames)
    }

    pub fn finish(&mut self) -> Result<Vec<StreamEvent>, ProviderError> {
        if self.done {
            return Ok(vec![]);
        }
        let frames: Vec<Frame> = match self.framing {
            Framing::Sse => self.sse.finish().into_iter().map(|e| Frame { event: e.event, data: e.data }).collect(),
            Framing::Ndjson | Framing::Lines => self.lines.finish().into_iter().map(|l| Frame { event: None, data: l }).collect(),
        };
        let mut out = self.handle(frames)?;
        if !self.done {
            for ev in self.decoder.finish() {
                if self.done {
                    break;
                }
                if matches!(ev, StreamEvent::Done { .. }) {
                    self.done = true;
                }
                out.push(ev);
            }
        }
        if !self.done {
            self.done = true;
            out.push(StreamEvent::Done { stop_reason: StopReason::EndTurn });
        }
        Ok(out)
    }
}

pub fn cancelled_stream() -> ChatStream {
    Box::pin(futures::stream::once(async { Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled }) }))
}

/// Drive an HTTP response body through a decoder.
/// On a mid-stream error the stream yields the `Err` and ends (no `Done`).
pub fn drive<D: Decoder>(resp: reqwest::Response, framing: Framing, decoder: D, cancel: CancellationToken) -> ChatStream {
    let s = async_stream::stream! {
        let mut pipe = Pipeline::new(framing, decoder);
        let mut body = resp.bytes_stream();
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => {
                    yield Ok(StreamEvent::Done { stop_reason: StopReason::Cancelled });
                    return;
                }
                r = tokio::time::timeout(STREAM_IDLE_TIMEOUT, body.next()) => r,
            };
            match next {
                Err(_) => {
                    yield Err(ProviderError::network("stream idle timeout (no data for 120s)"));
                    return;
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    yield Err(map_reqwest_err(e));
                    return;
                }
                Ok(Some(Ok(chunk))) => match pipe.push(chunk.as_ref()) {
                    Ok(evs) => {
                        for ev in evs { yield Ok(ev); }
                        if pipe.is_done() { return; }
                    }
                    Err(e) => { yield Err(e); return; }
                },
            }
        }
        match pipe.finish() {
            Ok(evs) => { for ev in evs { yield Ok(ev); } }
            Err(e) => yield Err(e),
        }
    };
    Box::pin(s)
}

/// Test helper: replay a fixture (split into small chunks to exercise framing).
#[cfg(test)]
pub fn replay<D: Decoder>(framing: Framing, decoder: D, fixture: &str, chunk: usize) -> Result<Vec<StreamEvent>, ProviderError> {
    let mut p = Pipeline::new(framing, decoder);
    let mut out = Vec::new();
    for c in fixture.as_bytes().chunks(chunk.max(1)) {
        out.extend(p.push(c)?);
    }
    out.extend(p.finish()?);
    Ok(out)
}

/// Parse accumulated tool-call arguments; invalid JSON is wrapped as `{"_raw": "..."}`.
pub fn parse_tool_args(raw: &str) -> serde_json::Value {
    let t = raw.trim();
    if t.is_empty() {
        return serde_json::json!({});
    }
    match serde_json::from_str::<serde_json::Value>(t) {
        Ok(v) => v,
        Err(_) => serde_json::json!({ "_raw": raw }),
    }
}
