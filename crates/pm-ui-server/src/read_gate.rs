//! Read budget of a loopback socket that has not proved the token yet (S2-76).
//!
//! The WebSocket of an authenticated window may carry frames up to [`crate::conn::MAX_PAYLOAD`] (attachments), and axum
//! sets one frame limit for the whole socket. So the limit before the token check is kept one level lower: every
//! accepted TCP stream is a [`GatedStream`]. While it speaks plain HTTP it reads freely; once it upgrades to a
//! WebSocket it may read only [`PRE_AUTH_READ_BUDGET`] bytes until the `connect` frame proved the token. A peer that
//! sends more (one big frame, or a stream of pings) gets a read error and the socket ends, so the server never buffers
//! more than the budget for a socket it does not know.
//!
//! A socket that does not upgrade is limited too: it is closed after [`HTTP_IDLE`] without a byte in either direction,
//! and at most [`MAX_HTTP_SOCKETS`] are open at once; one more closes the one that was quiet for longest. So a program
//! that opens connections and sends nothing cannot use up the files this process may open.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{ready, Context, Poll, Waker};
use std::time::Duration;

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, Sleep};

use crate::ctx::lk;

/// Bytes a WebSocket may read before the token is proved: the largest `connect` frame plus room for frame headers,
/// pings and what the HTTP layer read ahead.
pub(crate) const PRE_AUTH_READ_BUDGET: usize = crate::conn::MAX_HANDSHAKE_FRAME + 16 * 1024;

/// How long a socket that speaks plain HTTP may stay silent. The browser opens a new one when it needs it.
pub(crate) const HTTP_IDLE: Duration = Duration::from_secs(8);
/// Most sockets that speak plain HTTP at once (a browser uses about six per page load).
pub(crate) const MAX_HTTP_SOCKETS: usize = 64;

const HTTP: u8 = 0;
const PRE_AUTH: u8 = 1;
const SPENT: u8 = 2;
const OPEN: u8 = 3;

/// Sockets cut because they spent the pre-auth budget (process-wide; tests read it).
pub(crate) static PRE_AUTH_CUTS: AtomicUsize = AtomicUsize::new(0);

/// Shared state of one accepted socket: the HTTP handler starts the budget, the connection opens it after the token.
#[derive(Debug)]
pub(crate) struct ReadGate {
    state: AtomicU8,
    read: AtomicUsize,
    /// Last byte in either direction while it speaks HTTP.
    active: Mutex<Instant>,
    /// Closed to make room for a newer socket; the waker ends a read that waits.
    evicted: AtomicBool,
    reader: Mutex<Option<Waker>>,
}

impl Default for ReadGate {
    fn default() -> Self {
        Self { state: AtomicU8::new(HTTP), read: AtomicUsize::new(0), active: Mutex::new(Instant::now()), evicted: AtomicBool::new(false), reader: Mutex::new(None) }
    }
}

impl ReadGate {
    /// From now on reads count against [`PRE_AUTH_READ_BUDGET`] (called when the socket upgrades to a WebSocket).
    pub(crate) fn start_pre_auth(&self) {
        self.read.store(0, Ordering::SeqCst);
        self.state.store(PRE_AUTH, Ordering::SeqCst);
    }

    /// The token is proved: no budget any more (the WebSocket frame limit still applies).
    pub(crate) fn open(&self) {
        let _ = self.state.compare_exchange(PRE_AUTH, OPEN, Ordering::SeqCst, Ordering::SeqCst);
    }

    fn speaks_http(&self) -> bool {
        self.state.load(Ordering::SeqCst) == HTTP
    }

    fn touch(&self) {
        if self.speaks_http() {
            *lk(&self.active) = Instant::now();
        }
    }

    fn evict(&self) {
        self.evicted.store(true, Ordering::SeqCst);
        if let Some(w) = lk(&self.reader).take() {
            w.wake();
        }
    }

    /// Whether the socket was cut for reading past the budget.
    pub(crate) fn spent(&self) -> bool {
        self.state.load(Ordering::SeqCst) == SPENT
    }
}

/// What the handler gets for each connection (axum connect info): the gate of its socket.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConnGate(pub Arc<ReadGate>);

/// A stream that enforces its [`ReadGate`].
pub(crate) struct GatedStream<S> {
    inner: S,
    gate: Arc<ReadGate>,
    /// Wakes the read when the socket was silent for [`HTTP_IDLE`].
    idle: Option<Pin<Box<Sleep>>>,
    /// [`HTTP_IDLE`]; shorter in tests.
    idle_limit: Duration,
}

impl<S> GatedStream<S> {
    pub(crate) fn new(inner: S) -> Self {
        Self { inner, gate: Arc::new(ReadGate::default()), idle: None, idle_limit: HTTP_IDLE }
    }
}

fn silent_too_long() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "no request")
}

fn budget_spent() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "too much data before authentication")
}

impl<S: AsyncRead + Unpin> AsyncRead for GatedStream<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        match this.gate.state.load(Ordering::SeqCst) {
            OPEN => Pin::new(&mut this.inner).poll_read(cx, buf),
            HTTP => {
                if let Poll::Ready(r) = Pin::new(&mut this.inner).poll_read(cx, buf) {
                    this.gate.touch();
                    return Poll::Ready(r);
                }
                // registered before the check, so an eviction in between is not missed
                *lk(&this.gate.reader) = Some(cx.waker().clone());
                if this.gate.evicted.load(Ordering::SeqCst) {
                    return Poll::Ready(Err(silent_too_long()));
                }
                loop {
                    let deadline = *lk(&this.gate.active) + this.idle_limit;
                    if Instant::now() >= deadline {
                        return Poll::Ready(Err(silent_too_long()));
                    }
                    let idle = this.idle.get_or_insert_with(|| Box::pin(tokio::time::sleep_until(deadline)));
                    if idle.deadline() != deadline {
                        idle.as_mut().reset(deadline);
                    }
                    ready!(idle.as_mut().poll(cx));
                }
            }
            SPENT => Poll::Ready(Err(budget_spent())),
            _ => {
                let left = PRE_AUTH_READ_BUDGET.saturating_sub(this.gate.read.load(Ordering::SeqCst));
                if left == 0 {
                    if this.gate.state.swap(SPENT, Ordering::SeqCst) != SPENT {
                        PRE_AUTH_CUTS.fetch_add(1, Ordering::SeqCst);
                    }
                    return Poll::Ready(Err(budget_spent()));
                }
                // Read at most what is left into a small buffer of our own (only the few pre-auth reads pay the copy).
                let mut tmp = [0u8; 8192];
                let cap = left.min(buf.remaining()).min(tmp.len());
                let mut sub = ReadBuf::new(&mut tmp[..cap]);
                ready!(Pin::new(&mut this.inner).poll_read(cx, &mut sub))?;
                let n = sub.filled().len();
                this.gate.read.fetch_add(n, Ordering::SeqCst);
                buf.put_slice(sub.filled());
                Poll::Ready(Ok(()))
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for GatedStream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        self.gate.touch();
        Pin::new(&mut self.inner).poll_write(cx, data)
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        self.gate.touch();
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The loopback listener: every accepted socket is a [`GatedStream`].
pub(crate) struct GatedListener {
    tcp: TcpListener,
    http: HttpSockets,
}

impl GatedListener {
    pub(crate) fn new(tcp: TcpListener) -> Self {
        Self { tcp, http: HttpSockets::default() }
    }
}

/// The open sockets that speak plain HTTP.
#[derive(Default)]
struct HttpSockets(Vec<Weak<ReadGate>>);

impl HttpSockets {
    /// Add a socket; when there are too many, the one that was quiet for longest ends.
    fn add(&mut self, gate: &Arc<ReadGate>) {
        self.0.retain(|g| g.upgrade().is_some_and(|g| g.speaks_http() && !g.evicted.load(Ordering::SeqCst)));
        if self.0.len() >= MAX_HTTP_SOCKETS {
            if let Some(quiet) = self.0.iter().filter_map(Weak::upgrade).min_by_key(|g| *lk(&g.active)) {
                quiet.evict();
            }
        }
        self.0.push(Arc::downgrade(gate));
    }
}

impl Listener for GatedListener {
    type Io = GatedStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (s, a) = Listener::accept(&mut self.tcp).await;
        let s = GatedStream::new(s);
        self.http.add(&s.gate);
        (s, a)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.tcp.local_addr()
    }
}

impl Connected<IncomingStream<'_, GatedListener>> for ConnGate {
    fn connect_info(stream: IncomingStream<'_, GatedListener>) -> Self {
        ConnGate(stream.io().gate.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Reads until the stream fails or ends; returns the byte count and whether it failed.
    async fn drain<S: AsyncRead + Unpin>(s: &mut S) -> (usize, bool) {
        let mut total = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match s.read(&mut buf).await {
                Ok(0) => return (total, false),
                Ok(n) => total += n,
                Err(_) => return (total, true),
            }
        }
    }

    #[tokio::test]
    async fn a_socket_before_the_token_reads_no_more_than_the_budget() {
        let (mut peer, server) = tokio::io::duplex(16 * 1024);
        let mut s = GatedStream::new(server);
        let gate = s.gate.clone();
        gate.start_pre_auth();
        let writer = tokio::spawn(async move {
            let chunk = vec![b'x'; 64 * 1024];
            for _ in 0..32 {
                if peer.write_all(&chunk).await.is_err() {
                    break;
                }
            }
        });
        let (read, failed) = drain(&mut s).await;
        assert!(failed, "the read must fail once the budget is spent");
        assert_eq!(read, PRE_AUTH_READ_BUDGET, "2 MiB sent, only the budget read");
        assert!(gate.spent());
        drop(s);
        let _ = writer.await;
    }

    #[tokio::test]
    async fn http_and_authenticated_sockets_read_without_a_budget() {
        for authenticated in [false, true] {
            let (mut peer, server) = tokio::io::duplex(16 * 1024);
            let mut s = GatedStream::new(server);
            if authenticated {
                s.gate.start_pre_auth();
                s.gate.open();
            }
            let size = 4 * PRE_AUTH_READ_BUDGET;
            let writer = tokio::spawn(async move {
                peer.write_all(&vec![b'y'; size]).await.unwrap();
            });
            let (read, failed) = drain(&mut s).await;
            writer.await.unwrap();
            assert_eq!((read, failed), (size, false));
            assert!(!s.gate.spent());
        }
    }

    /// qa7 system 1: a connection that sends no request ends on its own; one that upgraded does not.
    #[tokio::test]
    async fn a_silent_http_socket_ends_and_a_websocket_does_not() {
        for (upgraded, ends) in [(false, true), (true, false)] {
            let (mut peer, server) = tokio::io::duplex(1024);
            let mut s = GatedStream::new(server);
            s.idle_limit = Duration::from_millis(50);
            let mut buf = [0u8; 8];
            peer.write_all(b"GET").await.unwrap();
            assert_eq!(s.read(&mut buf).await.unwrap(), 3);
            if upgraded {
                s.gate.start_pre_auth();
                s.gate.open();
            }
            let r = tokio::time::timeout(if ends { Duration::from_secs(30) } else { Duration::from_millis(300) }, s.read(&mut buf)).await;
            assert_eq!(r.is_ok_and(|r| r.is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)), ends);
        }
    }

    /// qa7 system 1: the number of silent connections is capped; the quietest one makes room.
    #[tokio::test]
    async fn too_many_http_sockets_close_the_quietest() {
        let mut open = HttpSockets::default();
        let mut sockets = Vec::new();
        for _ in 0..MAX_HTTP_SOCKETS {
            let (peer, server) = tokio::io::duplex(64);
            let s = GatedStream::new(server);
            open.add(&s.gate);
            sockets.push((peer, s));
        }
        let start = Instant::now();
        for (i, (_, s)) in sockets.iter().enumerate() {
            *lk(&s.gate.active) = start + Duration::from_millis(if i == 5 { 0 } else { 1 + i as u64 });
        }
        let (_peer, server) = tokio::io::duplex(64);
        let newest = GatedStream::new(server);
        open.add(&newest.gate);
        let (_, quiet) = &mut sockets[5];
        assert!(quiet.read(&mut [0u8; 8]).await.is_err(), "the quietest socket ends");
        assert!(!newest.gate.evicted.load(Ordering::SeqCst) && !sockets[0].1.gate.evicted.load(Ordering::SeqCst));
        open.add(&newest.gate);
        assert!(open.0.len() <= MAX_HTTP_SOCKETS + 1);
    }

    struct NoChat(pm_types::ProviderConfig);
    #[async_trait::async_trait]
    impl pm_types::Provider for NoChat {
        fn config(&self) -> &pm_types::ProviderConfig {
            &self.0
        }
        async fn list_models(&self) -> Result<Vec<pm_types::ModelInfo>, pm_types::ProviderError> {
            Ok(vec![])
        }
        async fn chat_stream(&self, _req: pm_types::ChatRequest, _c: pm_types::CancellationToken) -> Result<pm_types::ChatStream, pm_types::ProviderError> {
            Err(pm_types::ProviderError::Network { message: "offline test provider".into() })
        }
    }
    struct NoProviders;
    impl pm_types::ProviderFactory for NoProviders {
        fn build(&self, cfg: &pm_types::ProviderConfig, _key: Option<String>) -> Arc<dyn pm_types::Provider> {
            Arc::new(NoChat(cfg.clone()))
        }
    }

    async fn server() -> crate::UiServer {
        let store = pm_store::SqliteStore::open_in_memory().unwrap();
        let hub = crate::UiEventHub::new();
        let gate = Arc::new(crate::UiPermissionGate::new());
        let router = pm_router::Router::new(store.clone(), Arc::new(pm_router::MemorySecrets::new()), Arc::new(NoProviders), pm_router::Router::builtin_catalog()).await.unwrap();
        let tools: Arc<dyn pm_types::ToolRegistry> = Arc::new(pm_types::StaticTools(vec![]));
        let engine = pm_engine::Engine::new(
            pm_engine::EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() },
            pm_engine::EngineConfig::default(),
        );
        let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
        let deps = crate::UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
        crate::UiServer::new(deps, crate::UiConfig { token: Some("read-gate-token-0123456789".into()), tick_interval_ms: 60_000, ..Default::default() })
    }

    type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

    async fn open_ws(port: u16) -> Ws {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{port}").parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let challenge = next_text(&mut ws).await.expect("challenge");
        assert!(challenge.contains("connect.challenge"), "{challenge}");
        ws
    }

    /// The next text frame, or `None` once the socket ended.
    async fn next_text(ws: &mut Ws) -> Option<String> {
        use futures::StreamExt;
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(30), ws.next()).await.expect("no answer from the server") {
                Some(Ok(Message::Text(t))) => return Some(t.to_string()),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => continue,
            }
        }
    }

    async fn send(ws: &mut Ws, text: String) {
        use futures::SinkExt;
        // The server may stop reading in the middle of a big frame; the send then fails or stalls, both are fine.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(30), ws.send(tokio_tungstenite::tungstenite::Message::Text(text.into()))).await;
    }

    /// The big-frame probe of re6-rpc-auth.md: before the token a 2 MiB frame is cut at the budget, the server does not
    /// read (and keep) it; after the token the same frame is served.
    #[tokio::test]
    async fn a_big_frame_is_cut_before_the_token_and_served_after_it() {
        let srv = server().await;
        let port = srv.start().await.unwrap().port();
        let pad = "p".repeat(2 * 1024 * 1024);

        let cuts = PRE_AUTH_CUTS.load(Ordering::SeqCst);
        let mut ws = open_ws(port).await;
        let big_connect = serde_json::json!({ "type": "req", "id": "c1", "method": "connect", "params": { "pad": pad } });
        send(&mut ws, big_connect.to_string()).await;
        assert_eq!(next_text(&mut ws).await, None, "the socket ends without an answer");
        // The cut is counted by the server task; wait for it (no fixed sleep decides the result).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while PRE_AUTH_CUTS.load(Ordering::SeqCst) == cuts {
            assert!(std::time::Instant::now() < deadline, "the server never hit the pre-auth budget");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let mut ws = open_ws(port).await;
        let hello = serde_json::json!({ "type": "req", "id": "c1", "method": "connect", "params": { "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": "read-gate-token-0123456789" } } });
        send(&mut ws, hello.to_string()).await;
        loop {
            let t = next_text(&mut ws).await.expect("hello-ok");
            if t.contains("hello-ok") {
                break;
            }
        }
        send(&mut ws, serde_json::json!({ "type": "req", "id": "h1", "method": "health", "params": { "pad": "p".repeat(2 * 1024 * 1024) } }).to_string()).await;
        loop {
            let t = next_text(&mut ws).await.expect("the signed-in socket stays open for a big frame");
            if t.contains("\"id\":\"h1\"") {
                break;
            }
        }
        srv.stop().await;
    }
}
