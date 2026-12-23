//! [`UiEventHub`]: the single entry point the composition root feeds with every `AgentEvent`.

use std::sync::{Arc, Mutex};

use pm_types::{AgentEvent, EventSink};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};

/// One OpenClaw event frame (payload only; the connection wraps it).
#[derive(Debug, Clone)]
pub struct OutFrame {
    pub event: String,
    pub payload: Value,
    /// Run this frame belongs to (used to hold run frames back until the `chat.send` ack is written).
    pub run_key: Option<String>,
    /// The same payload in the other UI language, for a frame that carries text for people: `(payload_is_turkish,
    /// other)`. Each connection sends the one in its own language (S2-77). `None` = the payload has no such text.
    pub other_language: Option<(bool, Value)>,
    /// Only this connection gets the frame (dictated text belongs to the window that dictates). `None` = every one.
    pub only_connection: Option<String>,
}

impl OutFrame {
    pub fn new(event: &str, payload: Value) -> Self {
        Self { event: event.to_string(), payload, run_key: None, other_language: None, only_connection: None }
    }
    pub fn for_run(mut self, run: &str) -> Self {
        self.run_key = Some(run.to_string());
        self
    }
    /// Send the frame to the window whose request is being handled only; outside a request to every window.
    pub fn for_requester(mut self) -> Self {
        self.only_connection = crate::translate::request_connection();
        self
    }
    /// Whether the connection `conn_id` gets this frame.
    pub fn is_for(&self, conn_id: &str) -> bool {
        self.only_connection.as_deref().is_none_or(|c| c == conn_id)
    }
    /// Attach the payload in the other language: `payload_is_turkish` says which one `self.payload` is.
    pub fn with_other_language(mut self, payload_is_turkish: bool, other: Value) -> Self {
        self.other_language = Some((payload_is_turkish, other));
        self
    }
    /// The payload for a reader of `turkish`.
    pub fn payload_for(&self, turkish: bool) -> &Value {
        match &self.other_language {
            Some((payload_tr, other)) if *payload_tr != turkish => other,
            _ => &self.payload,
        }
    }
}

struct HubShared {
    tx: mpsc::UnboundedSender<AgentEvent>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
    frames: broadcast::Sender<Arc<OutFrame>>,
}

/// Collects Polymind `AgentEvent`s, translates them (see `translate.rs`) and broadcasts the resulting
/// OpenClaw frames to every connected UI.
///
/// Typical wiring: create the hub first, give `hub.event_sink()` to the engine / router / MCP manager
/// (fan out together with your other sinks) and pass the hub in [`crate::UiDeps`].
#[derive(Clone)]
pub struct UiEventHub {
    shared: Arc<HubShared>,
}

impl Default for UiEventHub {
    fn default() -> Self {
        Self::new()
    }
}

impl UiEventHub {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (frames, _) = broadcast::channel(8192);
        Self { shared: Arc::new(HubShared { tx, rx: Mutex::new(Some(rx)), frames }) }
    }

    /// Feed one event (non-blocking, order preserving).
    pub fn emit(&self, ev: AgentEvent) {
        let _ = self.shared.tx.send(ev);
    }

    /// `EventSink` that forwards into the hub.
    pub fn event_sink(&self) -> EventSink {
        let hub = self.clone();
        EventSink::new(move |e| hub.emit(e))
    }

    /// Receive the translated frames (one receiver per connection).
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<OutFrame>> {
        self.shared.frames.subscribe()
    }

    /// How many UI connections are open right now (every connection holds one receiver).
    pub fn client_count(&self) -> usize {
        self.shared.frames.receiver_count()
    }

    /// Broadcast an already built frame to every connection.
    pub fn broadcast(&self, frame: OutFrame) {
        let _ = self.shared.frames.send(Arc::new(frame));
    }

    pub(crate) fn take_receiver(&self) -> Option<mpsc::UnboundedReceiver<AgentEvent>> {
        self.shared.rx.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Hand the receiver back after the translator stopped, so a later `UiServer::start` translates events again
    /// (events emitted meanwhile wait in the channel).
    pub(crate) fn restore_receiver(&self, rx: mpsc::UnboundedReceiver<AgentEvent>) {
        *self.shared.rx.lock().unwrap_or_else(|e| e.into_inner()) = Some(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_reader_gets_its_own_language() {
        let f = OutFrame::new("agent", json!({ "m": "Merhaba" })).with_other_language(true, json!({ "m": "Hello" }));
        assert_eq!(f.payload_for(true)["m"], "Merhaba");
        assert_eq!(f.payload_for(false)["m"], "Hello");
        let plain = OutFrame::new("tick", json!({ "ts": 1 }));
        assert_eq!(plain.payload_for(true), plain.payload_for(false));
    }
}
