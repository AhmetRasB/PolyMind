//! Transport seam of one gateway connection: a duplex stream of JSON text frames.
//!
//! The loopback server runs a connection over an axum WebSocket ([`WsIo`]); the remote link (`pm-remote`) serves a
//! phone session that arrives through the relay tunnel over a pair of async channels ([`ChannelIo`]). Both carry the
//! same text frames and run the unchanged `connect.challenge` / `connect` / `hello-ok` flow.

use std::sync::{Arc, Mutex};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use tokio::sync::mpsc;

/// What the connection loop sees from the transport.
#[derive(Debug)]
pub enum Inbound {
    /// One JSON text frame.
    Text(String),
    /// Transport-level ping (the connection answers with [`FrameIo::send_pong`]).
    Ping(Vec<u8>),
    /// Transport-level pong (ignored).
    Pong,
    /// Anything else (binary frames): ignored in the main loop, a protocol error during the handshake.
    Other,
    /// The peer is gone (close frame, EOF or transport error).
    Closed,
}

/// A duplex stream of text frames. `recv` must be cancel-safe (it is used inside `select!`).
#[async_trait::async_trait]
pub trait FrameIo: Send {
    async fn recv(&mut self) -> Inbound;
    /// Send one text frame. `false` = the peer is gone or too slow; the connection ends.
    async fn send_text(&mut self, text: String) -> bool;
    async fn send_pong(&mut self, payload: Vec<u8>);
    /// Close with a WebSocket-style code and reason (1000 normal, 1008 policy, 1013 slow consumer, ...).
    async fn close(&mut self, code: u16, reason: &str);
    /// The peer proved the token: transport limits that only apply before that are lifted. Default: nothing to lift.
    fn authenticated(&mut self) {}
    /// The transport stopped reading because the peer sent too much before proving the token. Default: never.
    fn cut_before_auth(&self) -> bool {
        false
    }
}

/// The axum WebSocket of the loopback listener, with the read budget of its socket (S2-76).
pub(crate) struct WsIo(pub WebSocket, pub Option<Arc<crate::read_gate::ReadGate>>);

#[async_trait::async_trait]
impl FrameIo for WsIo {
    async fn recv(&mut self) -> Inbound {
        match self.0.recv().await {
            Some(Ok(Message::Text(t))) => Inbound::Text(t.to_string()),
            Some(Ok(Message::Ping(p))) => Inbound::Ping(p.to_vec()),
            Some(Ok(Message::Pong(_))) => Inbound::Pong,
            Some(Ok(Message::Binary(_))) => Inbound::Other,
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => Inbound::Closed,
        }
    }
    async fn send_text(&mut self, text: String) -> bool {
        self.0.send(Message::Text(text.into())).await.is_ok()
    }
    async fn send_pong(&mut self, payload: Vec<u8>) {
        let _ = self.0.send(Message::Pong(payload.into())).await;
    }
    async fn close(&mut self, code: u16, reason: &str) {
        let _ = self.0.send(Message::Close(Some(CloseFrame { code, reason: reason.to_string().into() }))).await;
    }
    fn authenticated(&mut self) {
        if let Some(g) = &self.1 {
            g.open();
        }
    }
    fn cut_before_auth(&self) -> bool {
        self.1.as_ref().is_some_and(|g| g.spent())
    }
}

/// A [`FrameIo`] over two bounded channels of text frames: the server side of a tunnelled phone session.
///
/// The remote link keeps the [`ChannelPeer`]: frames from the phone go into `peer.inbound`, frames for the phone come
/// out of `peer.outbound`. When the connection ends, `outbound` yields `None` and [`ChannelPeer::close_reason`] says why.
/// A full `outbound` queue (peer too slow) ends the session with code 1013, same as a lagging local socket.
pub struct ChannelIo {
    rx: mpsc::Receiver<String>,
    tx: mpsc::Sender<String>,
    close: Arc<Mutex<Option<(u16, String)>>>,
}

/// The other end of a [`ChannelIo`].
pub struct ChannelPeer {
    /// Frames received from the phone (already reassembled and decrypted JSON text).
    pub inbound: mpsc::Sender<String>,
    /// Frames to send to the phone (JSON text).
    pub outbound: mpsc::Receiver<String>,
    close: Arc<Mutex<Option<(u16, String)>>>,
}

impl ChannelPeer {
    /// The code and reason the server closed with, if it did ([`FrameIo::close`]).
    pub fn close_reason(&self) -> Option<(u16, String)> {
        self.close.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl ChannelIo {
    /// `capacity` frames of queue in each direction (at least 1).
    pub fn pair(capacity: usize) -> (ChannelIo, ChannelPeer) {
        let cap = capacity.max(1);
        let (in_tx, in_rx) = mpsc::channel(cap);
        let (out_tx, out_rx) = mpsc::channel(cap);
        let close = Arc::new(Mutex::new(None));
        (ChannelIo { rx: in_rx, tx: out_tx, close: close.clone() }, ChannelPeer { inbound: in_tx, outbound: out_rx, close })
    }
}

#[async_trait::async_trait]
impl FrameIo for ChannelIo {
    async fn recv(&mut self) -> Inbound {
        match self.rx.recv().await {
            Some(t) => Inbound::Text(t),
            None => Inbound::Closed,
        }
    }
    async fn send_text(&mut self, text: String) -> bool {
        match self.tx.try_send(text) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                // The first reason wins, same as `close`: a session the server already closed keeps its own code.
                self.close.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| (1013, "slow consumer".into()));
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }
    async fn send_pong(&mut self, _payload: Vec<u8>) {}
    async fn close(&mut self, code: u16, reason: &str) {
        let mut g = self.close.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            *g = Some((code, reason.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn channel_io_round_trip_and_close_reason() {
        let (mut io, mut peer) = ChannelIo::pair(2);
        peer.inbound.send("hi".into()).await.unwrap();
        assert!(matches!(io.recv().await, Inbound::Text(t) if t == "hi"));
        assert!(io.send_text("a".into()).await);
        assert_eq!(peer.outbound.recv().await.as_deref(), Some("a"));
        // queue full: the session ends with 1013
        assert!(io.send_text("1".into()).await);
        assert!(io.send_text("2".into()).await);
        assert!(!io.send_text("3".into()).await);
        assert_eq!(peer.close_reason(), Some((1013, "slow consumer".into())));
        drop(peer.inbound);
        assert!(matches!(io.recv().await, Inbound::Closed));
    }

    #[tokio::test]
    async fn the_first_close_reason_wins_and_a_gone_peer_is_not_slow() {
        let (mut io, peer) = ChannelIo::pair(0);
        // capacity 0 is raised to 1
        assert!(io.send_text("a".into()).await);
        io.close(1008, "policy").await;
        assert!(!io.send_text("b".into()).await, "queue full");
        io.close(1000, "bye").await;
        assert_eq!(peer.close_reason(), Some((1008, "policy".into())));
        // the phone side went away: sending fails without inventing a slow-consumer reason
        let (mut io, peer) = ChannelIo::pair(4);
        let reason = peer.close.clone();
        drop(peer);
        assert!(!io.send_text("x".into()).await);
        assert_eq!(*reason.lock().unwrap(), None);
    }
}
