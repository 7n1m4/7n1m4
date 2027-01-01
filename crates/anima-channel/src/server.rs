// SPDX-License-Identifier: MIT

//! The TCP WebSocket channel server.
//!
//! One thread per accepted connection; the accept loop is non-blocking and
//! polls a stop flag every ~10 ms so [`ServerHandle::stop`] can shut it down
//! cleanly. The HTTP upgrade handshake has a 10-second deadline; sockets that
//! do not complete the upgrade within it are dropped. After the upgrade, each
//! connection is reaped by the dead-peer TTL ([`DEAD_PEER_TTL`]): the socket's
//! read timeout doubles as the TTL timer, and any decoded frame (including
//! heartbeat pings) refreshes `last_seen`. This also covers the
//! authenticated and pre-auth idle cases with one code path.
//!
//! When constructed with a rustls [`rustls::ServerConfig`] the listener
//! speaks `wss://`; otherwise it speaks plaintext. The cert chain is loaded
//! by the caller (see [`crate::certs::server_config`]); this module performs
//! no certificate management of its own.
//!
//! Each connection is also registered with a shared [`EventBus`], the Wave 0
//! server-initiated event lane. The read timeout is shortened to
//! [`DEFAULT_EVENT_POLL_INTERVAL`] so the thread can drain its bounded lane and
//! push `event` frames without a preceding client frame; the dead-peer TTL is
//! still measured from inbound frames only.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::ChannelConfig;
use crate::dispatch::{RendererHandlers, RpcContext};
use crate::event_bus::{EventBus, DEFAULT_EVENT_POLL_INTERVAL};
use crate::session::{
    Session, SessionOutcome, CLOSE_GOING_AWAY, CLOSE_MESSAGE_TOO_BIG, CLOSE_PROTOCOL_ERROR,
    CLOSE_UNSUPPORTED_DATA,
};
use crate::ws::{
    accept_key, encode_frame, parse_upgrade_request, upgrade_request_complete, upgrade_response,
    DecodeError, Frame, FrameDecoder, UpgradeError, MAX_HTTP_HEADER_BYTES, MAX_WS_PAYLOAD_BYTES,
    OP_BINARY, OP_CLOSE, OP_CONTINUATION, OP_PING, OP_PONG, OP_TEXT,
};

/// How long a client may take to send the HTTP upgrade headers.
const HANDSHAKE_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Post-upgrade writes are bounded: a write that does not complete within
/// this deadline closes the peer.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum time the connection reader waits for a registered RPC handler.
/// Long-running renderer verbs (MCP/ACP tools) must not hold the reader: the
/// worker keeps running, and the client receives `rpc_handler_timeout`.
/// Must exceed the longest legitimate verb (ACP prompts default to 300 s);
/// the client-side tool timeouts provide the tight per-call bounds.
pub const HANDLER_DEADLINE: Duration = Duration::from_secs(330);

/// No frame from a peer for this long → close the connection with 1001. 75 s ≈ 2× the ~30 s heartbeat cadence of the SDK client; the app-level heartbeat is what keeps honest peers alive.
pub const DEAD_PEER_TTL: Duration = Duration::from_secs(75);

/// One accepted connection, either plaintext or TLS-wrapped.
///
/// The enum exists so the connection handler can be written once; the
/// underlying `Read`/`Write` impls delegate to the concrete stream. The
/// 10-second handshake deadline is configured on the `TcpStream` *before* it
/// is wrapped, and swapped for the dead-peer TTL after the HTTP upgrade
/// completes.
enum ConnectionStream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
}

impl ConnectionStream {
    /// Set the socket read timeout; the dead-peer TTL doubles as the
    /// post-upgrade read deadline so one timer covers both.
    fn set_timeouts(&mut self, read: Option<Duration>, write: Duration) -> io::Result<()> {
        match self {
            Self::Plain(stream) => {
                stream.set_read_timeout(read)?;
                stream.set_write_timeout(Some(write))
            }
            Self::Tls(stream) => {
                stream.sock.set_read_timeout(read)?;
                stream.sock.set_write_timeout(Some(write))
            }
        }
    }
}

impl Read for ConnectionStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for ConnectionStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

/// Timing and event-fanout settings handed to every accepted connection.
#[derive(Clone)]
struct ConnectionConfig {
    dead_peer_ttl: Duration,
    handler_deadline: Duration,
    write_timeout: Duration,
    /// Shared publisher handle for the Wave 0 event lane. Exposed via
    /// [`ChannelServer::event_bus`] so daemon services can publish events
    /// without touching sessions or sockets.
    event_bus: EventBus,
}

/// The bound, not-yet-running channel server.
pub struct ChannelServer {
    listener: TcpListener,
    token: Arc<str>,
    rpc: RpcContext,
    renderer_handlers: Arc<RendererHandlers>,
    tls: Option<Arc<rustls::ServerConfig>>,
    conn: ConnectionConfig,
}

impl ChannelServer {
    /// Bind `hostname:port`. Port `0` asks the OS for an ephemeral port.
    ///
    /// Binding is loopback-only by convention: the config defaults to
    /// `127.0.0.1` and `0.0.0.0` should be a deliberate choice (LAN access).
    /// No renderer handlers are registered; `renderer.*` replies with
    /// `rpc_not_implemented`. Use [`ChannelServer::bind_with_renderer`] to
    /// register some.
    pub fn bind(hostname: &str, port: u16, config: &ChannelConfig) -> io::Result<Self> {
        Self::bind_with_renderer(hostname, port, config, RendererHandlers::new())
    }

    /// Bind `hostname:port` with a renderer handler registry for
    /// `renderer.<method>` RPC dispatch. The map is wrapped in an `Arc` and
    /// shared with every accepted connection; handlers run on the
    /// connection's reader thread and receive/return plain JSON (never the
    /// token or the config).
    pub fn bind_with_renderer(
        hostname: &str,
        port: u16,
        config: &ChannelConfig,
        handlers: RendererHandlers,
    ) -> io::Result<Self> {
        Self::bind_common(hostname, port, config, handlers, None)
    }

    /// Like [`ChannelServer::bind_with_renderer`] but serves `wss://` using
    /// the given rustls configuration (see [`crate::certs::server_config`]).
    pub fn bind_with_renderer_tls(
        hostname: &str,
        port: u16,
        config: &ChannelConfig,
        handlers: RendererHandlers,
        tls: Arc<rustls::ServerConfig>,
    ) -> io::Result<Self> {
        Self::bind_common(hostname, port, config, handlers, Some(tls))
    }

    fn bind_common(
        hostname: &str,
        port: u16,
        config: &ChannelConfig,
        handlers: RendererHandlers,
        tls: Option<Arc<rustls::ServerConfig>>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((hostname, port))?;
        let bound_port = listener.local_addr()?.port();
        Ok(Self {
            listener,
            token: Arc::from(config.auth_token.as_str()),
            rpc: RpcContext::new(hostname.to_string(), bound_port),
            renderer_handlers: Arc::new(handlers),
            tls,
            conn: ConnectionConfig {
                dead_peer_ttl: DEAD_PEER_TTL,
                handler_deadline: HANDLER_DEADLINE,
                write_timeout: WRITE_TIMEOUT,
                event_bus: EventBus::with_defaults(),
            },
        })
    }

    /// Override the registered-handler deadline. Exists so tests can use a
    /// short deadline; production keeps [`HANDLER_DEADLINE`].
    pub fn with_handler_deadline(mut self, deadline: Duration) -> Self {
        self.conn.handler_deadline = deadline;
        self
    }

    /// Use an externally owned event bus. Lets a daemon create one bus and
    /// share it across servers or publish from services before the server
    /// starts. By default each server owns a fresh bus.
    pub fn with_event_bus(mut self, bus: EventBus) -> Self {
        self.conn.event_bus = bus;
        self
    }

    /// Cloneable handle for publishing events to every subscribed connection.
    /// Future daemon services (pipeline, chat) hold this and call
    /// [`EventBus::publish`]; they never write to a client socket.
    pub fn event_bus(&self) -> EventBus {
        self.conn.event_bus.clone()
    }

    /// The local address the socket is bound to (useful with port `0`).
    pub fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.listener.local_addr()
    }

    /// Serve forever (blocking). Used by the desktop app once it decides to
    /// start the channel server.
    pub fn run(self) -> io::Result<()> {
        let stop = Arc::new(AtomicBool::new(false));
        serve(
            self.listener,
            self.token,
            self.rpc,
            self.renderer_handlers,
            self.tls,
            self.conn,
            stop,
        )
    }

    /// Spawn the accept loop on a background thread.
    pub fn spawn(self) -> io::Result<ServerHandle> {
        let port = self.listener.local_addr()?.port();
        self.listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let token = self.token;
        let rpc = self.rpc;
        let renderer_handlers = self.renderer_handlers;
        let tls = self.tls;
        let conn = self.conn;
        let join = std::thread::Builder::new()
            .name("airi-channel-accept".to_string())
            .spawn(move || {
                serve(
                    self.listener,
                    token,
                    rpc,
                    renderer_handlers,
                    tls,
                    conn,
                    thread_stop,
                )
            })?;
        Ok(ServerHandle {
            port,
            stop,
            join: Some(join),
        })
    }
}

/// Handle to a running background server. Dropping it stops the accept loop
/// (existing connections are not force-closed).
pub struct ServerHandle {
    port: u16,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<io::Result<()>>>,
}

impl ServerHandle {
    /// The bound port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Signal the accept loop to stop and wait for it.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn serve(
    listener: TcpListener,
    token: Arc<str>,
    rpc: RpcContext,
    renderer_handlers: Arc<RendererHandlers>,
    tls: Option<Arc<rustls::ServerConfig>>,
    conn: ConnectionConfig,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        match listener.accept() {
            Ok((tcp, peer)) => {
                let token = Arc::clone(&token);
                let rpc = rpc.for_session();
                let renderer_handlers = Arc::clone(&renderer_handlers);
                let conn = conn.clone();
                // Configure the socket *before* any TLS wrapping: the
                // handshake deadline applies to the raw TCP stream, and the
                // HTTP upgrade phase must complete within it.
                if let Err(err) = tcp
                    .set_read_timeout(Some(HANDSHAKE_READ_TIMEOUT))
                    .and_then(|_| tcp.set_write_timeout(Some(WRITE_TIMEOUT)))
                    .and_then(|_| tcp.set_nonblocking(false))
                {
                    tracing::debug!(%peer, %err, "channel connection rejected at socket setup");
                    continue;
                }
                let stream = match &tls {
                    Some(config) => match rustls::ServerConnection::new(Arc::clone(config)) {
                        Ok(tls_conn) => {
                            ConnectionStream::Tls(Box::new(rustls::StreamOwned::new(tls_conn, tcp)))
                        }
                        Err(err) => {
                            tracing::warn!(%peer, %err, "TLS connection setup failed");
                            continue;
                        }
                    },
                    None => ConnectionStream::Plain(tcp),
                };
                if let Err(err) = std::thread::Builder::new()
                    .name(format!("airi-channel-conn-{peer}"))
                    .spawn(move || {
                        if let Err(err) =
                            handle_connection(stream, peer, &token, rpc, &renderer_handlers, &conn)
                        {
                            tracing::debug!(%peer, %err, "channel connection ended with error");
                        }
                    })
                {
                    // Never propagate spawn failure (EMFILE/ENOMEM) out of
                    // the accept loop; the client simply re-connects later.
                    eprintln!("airi-channel: failed to spawn connection thread for {peer}: {err}");
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                tracing::warn!(%err, "channel accept failed");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_connection(
    mut stream: ConnectionStream,
    peer: SocketAddr,
    token: &str,
    rpc: RpcContext,
    renderer_handlers: &Arc<RendererHandlers>,
    cfg: &ConnectionConfig,
) -> io::Result<()> {
    // --- HTTP Upgrade phase -------------------------------------------------
    let mut header_buf = Vec::with_capacity(1024);
    loop {
        if upgrade_request_complete(&header_buf) {
            break;
        }
        if header_buf.len() > MAX_HTTP_HEADER_BYTES {
            write_http_error(&mut stream, 431, "Request Header Fields Too Large")?;
            return Ok(());
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(()), // client went away mid-headers
            Ok(n) => header_buf.extend_from_slice(&chunk[..n]),
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                tracing::debug!("channel handshake timed out");
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }

    let request = match parse_upgrade_request(&header_buf) {
        Ok(req) => req,
        Err(UpgradeError::UnsupportedVersion(v)) => {
            tracing::debug!(version = %v, "channel upgrade rejected: bad version");
            write_http_error(&mut stream, 426, "Upgrade Required")?;
            return Ok(());
        }
        Err(err) => {
            tracing::debug!(%err, "channel upgrade rejected");
            write_http_error(&mut stream, 400, "Bad Request")?;
            return Ok(());
        }
    };

    let accept = accept_key(request.websocket_key().unwrap_or_default());
    stream.write_all(&upgrade_response(&accept))?;
    tracing::debug!(path = %request.path, "channel client upgraded");

    // --- WebSocket phase ----------------------------------------------------
    // The socket read timeout is short so the connection thread can poll its
    // event lane and push server-initiated frames even when the client sends
    // nothing. The dead-peer TTL is still measured against `last_seen`, which
    // only refreshes on inbound frames — event writes never keep a silent
    // peer alive. This is a byte-silence rule, not a TCP-liveness probe.
    let read_timeout = cfg.dead_peer_ttl.min(DEFAULT_EVENT_POLL_INTERVAL);
    stream.set_timeouts(Some(read_timeout), cfg.write_timeout)?;
    let mut session = Session::with_renderer(token.to_string(), rpc, Arc::clone(renderer_handlers))
        .with_handler_deadline(cfg.handler_deadline);
    // Register this connection's lane with the shared bus *before* any frames
    // are read; unsubscribe (the lane's default) means no events until the
    // client authenticates and calls `event.subscribe`.
    cfg.event_bus.register_lane(session.event_lane());
    let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    let mut fragments: Option<(u8, Vec<u8>)> = None;
    let mut last_seen = Instant::now();

    loop {
        let mut chunk = [0u8; 16 * 1024];
        let n = match stream.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                // No inbound frame: poll tick. Flush finished deferred
                // replies plus drained lane events (heartbeats/events pass
                // on this tick while an `acp.run` turn is still pending).
                let polled = session.poll_outcome();
                match write_outcome(&mut stream, &polled) {
                    Ok(()) => {}
                    Err(err)
                        if err.kind() == io::ErrorKind::WouldBlock
                            || err.kind() == io::ErrorKind::TimedOut =>
                    {
                        tracing::info!(%peer, %err, "closing connection: write timed out (dead peer)");
                        return Ok(());
                    }
                    Err(err) => return Err(err),
                }
                if last_seen.elapsed() >= cfg.dead_peer_ttl {
                    tracing::info!(%peer, ttl_ms = cfg.dead_peer_ttl.as_millis() as u64, "closing connection: no frames within dead-peer TTL");
                    send_close(&mut stream, CLOSE_GOING_AWAY, "going away (dead peer)");
                    return Ok(());
                }
                continue; // timeout fired earlier than the TTL; keep waiting
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        decoder.push(&chunk[..n]);

        loop {
            match decoder.next_frame() {
                Ok(Some(frame)) => {
                    last_seen = Instant::now();
                    if !handle_frame(&mut stream, &frame, &mut session, &mut fragments)? {
                        return Ok(());
                    }
                }
                Ok(None) => break,
                Err(DecodeError::FrameTooLarge { .. }) => {
                    send_close(&mut stream, CLOSE_MESSAGE_TOO_BIG, "message too big");
                    return Ok(());
                }
                Err(_) => {
                    send_close(&mut stream, CLOSE_PROTOCOL_ERROR, "protocol error");
                    return Ok(());
                }
            }
        }
        // An inbound frame may have been a subscribe RPC; flush any deferred
        // replies and events that arrived while it was handled, so they are
        // not delayed to the next poll tick.
        let polled = session.poll_outcome();
        match write_outcome(&mut stream, &polled) {
            Ok(()) => {}
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                tracing::info!(%peer, %err, "closing connection: write timed out (dead peer)");
                return Ok(());
            }
            Err(err) => return Err(err),
        }
    }
}

/// Write all text frames carried by an outcome, in order (replies first, then
/// server-initiated events). Event-only outcomes have no replies.
fn write_outcome(stream: &mut impl Write, outcome: &SessionOutcome) -> io::Result<()> {
    for text in outcome.replies.iter().chain(outcome.events.iter()) {
        stream.write_all(&encode_frame(OP_TEXT, text.as_bytes(), None))?;
    }
    Ok(())
}

/// Handle one decoded frame. Returns `false` when the connection should close.
fn handle_frame(
    stream: &mut impl Write,
    frame: &Frame,
    session: &mut Session,
    fragments: &mut Option<(u8, Vec<u8>)>,
) -> io::Result<bool> {
    match frame.opcode {
        OP_CLOSE => {
            // Echo the close payload back, then drop the connection.
            let _ = stream.write_all(&encode_frame(OP_CLOSE, &frame.payload, None));
            return Ok(false);
        }
        OP_PING => {
            stream.write_all(&encode_frame(OP_PONG, &frame.payload, None))?;
            return Ok(true);
        }
        OP_PONG => return Ok(true), // unsolicited pongs are fine
        OP_BINARY => {
            send_close(
                stream,
                CLOSE_UNSUPPORTED_DATA,
                "binary frames not supported",
            );
            return Ok(false);
        }
        OP_TEXT | OP_CONTINUATION => {}
        _ => {
            send_close(stream, CLOSE_PROTOCOL_ERROR, "unknown opcode");
            return Ok(false);
        }
    }

    // Text / continuation: reassemble fragmented messages.
    let message: Option<Vec<u8>> = match frame.opcode {
        OP_TEXT => {
            if fragments.is_some() {
                send_close(
                    stream,
                    CLOSE_PROTOCOL_ERROR,
                    "new text frame during fragmented message",
                );
                return Ok(false);
            }
            if frame.fin {
                Some(frame.payload.clone())
            } else {
                *fragments = Some((OP_TEXT, frame.payload.clone()));
                None
            }
        }
        OP_CONTINUATION => {
            let Some((_, buf)) = fragments.as_mut() else {
                send_close(
                    stream,
                    CLOSE_PROTOCOL_ERROR,
                    "continuation without initial frame",
                );
                return Ok(false);
            };
            buf.extend_from_slice(&frame.payload);
            if buf.len() as u64 > MAX_WS_PAYLOAD_BYTES {
                send_close(stream, CLOSE_MESSAGE_TOO_BIG, "message too big");
                return Ok(false);
            }
            if frame.fin {
                fragments.take().map(|(_, buf)| buf)
            } else {
                None
            }
        }
        _ => unreachable!("handled above"),
    };

    let Some(message) = message else {
        return Ok(true); // fragment buffered, wait for more
    };

    let text = match String::from_utf8(message) {
        Ok(t) => t,
        Err(_) => {
            // RFC 6455 §8.1: close 1007 on invalid UTF-8 in a text message.
            send_close(stream, 1007, "invalid UTF-8 in text message");
            return Ok(false);
        }
    };

    let mut outcome = session.handle_text(&text);
    // Merge finished deferred replies and server-initiated events into this
    // outcome so every frame shares one ordered write path. Both are no-ops
    // before auth; deferred replies ride `replies` (never the lossy lane).
    let polled = session.poll_outcome();
    outcome.replies.extend(polled.replies);
    outcome.events.extend(polled.events);
    write_outcome(stream, &outcome)?;
    if let Some(close) = outcome.close {
        send_close(stream, close.code, &close.reason);
        return Ok(false);
    }
    Ok(true)
}

/// Send a close frame; errors are ignored (we are tearing down anyway).
fn send_close(stream: &mut impl Write, code: u16, reason: &str) {
    let mut payload = code.to_be_bytes().to_vec();
    let bytes = reason.as_bytes();
    let keep = bytes.len().min(123); // close payloads are capped at 125 bytes
    payload.extend_from_slice(&bytes[..keep]);
    let _ = stream.write_all(&encode_frame(OP_CLOSE, &payload, None));
    let _ = stream.flush();
}

fn write_http_error(stream: &mut impl Write, code: u16, reason: &str) -> io::Result<()> {
    let body = format!("{code} {reason}\n");
    let response = format!(
        "HTTP/1.1 {code} {reason}\r\nConnection: close\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())
}
#[cfg(test)]
mod knob_tests {
    use super::*;
    use crate::wire::{EventPayload, EventTopic, GatewayEvent, LipSyncRmsData};

    const CLIENT_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
    const TOKEN: &str = "integration-test-token";
    const TEST_TTL: Duration = Duration::from_millis(300);

    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn test_port() -> u16 {
        std::env::var("CHANNEL_TEST_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    fn start_server_with_ttl(ttl: Duration) -> ServerHandle {
        let config = ChannelConfig {
            hostname: "127.0.0.1".to_string(),
            auth_token: TOKEN.to_string(),
            tls_config: None,
            allow_actions: None,
        };
        let mut server =
            ChannelServer::bind("127.0.0.1", test_port(), &config).expect("bind channel server");
        server.conn.dead_peer_ttl = ttl;
        server.spawn().expect("spawn channel server")
    }

    fn tcp_connect(port: u16) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .expect("write timeout");
        stream
    }

    /// Send the HTTP upgrade request; return the response header block.
    fn http_upgrade(stream: &mut TcpStream, port: u16) -> String {
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {CLIENT_KEY}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        );
        stream.write_all(request.as_bytes()).expect("send upgrade");

        let mut response = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).expect("read upgrade response");
            assert!(n > 0, "server closed connection during upgrade");
            response.extend_from_slice(&chunk[..n]);
            if response.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8(response).expect("utf8 response")
    }

    /// Send a masked text frame (client → server frames must be masked).
    fn send_masked_text(stream: &mut TcpStream, text: &str) {
        stream
            .write_all(&encode_frame(
                OP_TEXT,
                text.as_bytes(),
                Some([0x11, 0x22, 0x33, 0x44]),
            ))
            .expect("send text frame");
    }

    /// Read exactly one frame from the server (unmasked).
    fn read_frame(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> Frame {
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(frame) = decoder.next_frame().expect("decode frame") {
                return frame;
            }
            let n = stream.read(&mut chunk).expect("read frame");
            assert!(n > 0, "server closed connection while a frame was expected");
            decoder.push(&chunk[..n]);
        }
    }

    fn read_text_frame(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> serde_json::Value {
        let frame = read_frame(stream, decoder);
        assert_ne!(
            frame.opcode, OP_CLOSE,
            "server unexpectedly closed the connection"
        );
        serde_json::from_slice(&frame.payload).expect("json frame")
    }

    #[test]
    fn stalled_subscriber_is_closed_on_write_timeout() {
        let _guard = TEST_LOCK.lock().unwrap();
        let config = ChannelConfig {
            hostname: "127.0.0.1".to_string(),
            auth_token: TOKEN.to_string(),
            tls_config: None,
            allow_actions: None,
        };
        let mut server =
            ChannelServer::bind("127.0.0.1", test_port(), &config).expect("bind channel server");
        server.conn.dead_peer_ttl = TEST_TTL;
        server.conn.write_timeout = Duration::from_millis(10);
        let bus = server.event_bus();
        let handle = server.spawn().expect("spawn channel server");
        let port = handle.port();

        let mut stalled = tcp_connect(port);
        let mut stalled_decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
        let _ = http_upgrade(&mut stalled, port);
        send_masked_text(
            &mut stalled,
            r#"{"type":"auth","authToken":"integration-test-token"}"#,
        );
        let auth = read_text_frame(&mut stalled, &mut stalled_decoder);
        assert_eq!(auth, serde_json::json!({"type":"auth","ok":true}));
        send_masked_text(
            &mut stalled,
            r#"{"type":"rpc","action":"event.subscribe","payload":{"topics":["lip_sync.rms"]},"id":"stall-sub"}"#,
        );
        let subscribed = read_text_frame(&mut stalled, &mut stalled_decoder);
        assert_eq!(subscribed["type"], "rpc");
        assert_eq!(subscribed["ok"], true);
        assert_eq!(subscribed["id"], "stall-sub");

        // Fill both socket buffers without reading from the stalled client. The
        // server's next event write must time out and drop the connection.
        let padding = vec![0u8; 64 * 1024 * 1024];
        let frame = encode_frame(OP_TEXT, &padding, Some([0x55, 0x66, 0x77, 0x88]));
        let _ = stalled.write_all(&frame);
        std::thread::sleep(Duration::from_millis(100));
        bus.publish(GatewayEvent::new(
            EventTopic::LipSyncRms,
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "stall".to_string(),
                level: 0.9,
                seq: 0,
                ts_ms: 0,
            }),
        ));
        std::thread::sleep(Duration::from_millis(100));

        let mut chunk = vec![0u8; 64 * 1024 * 1024];
        let mut drained = 0usize;
        loop {
            let n = stalled.read(&mut chunk).expect("read stalled connection");
            if n == 0 {
                break;
            }
            drained += n;
            assert!(
                drained <= padding.len() + 1024,
                "server kept writing to a stalled peer: {drained} bytes"
            );
        }

        handle.stop();
    }

    #[test]
    fn silent_authenticated_peer_is_reaped_after_ttl() {
        let _guard = TEST_LOCK.lock().unwrap();
        let handle = start_server_with_ttl(TEST_TTL);
        let port = handle.port();
        let mut stream = tcp_connect(port);
        let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);

        let _ = http_upgrade(&mut stream, port);
        send_masked_text(
            &mut stream,
            r#"{"type":"auth","authToken":"integration-test-token"}"#,
        );
        let auth = read_text_frame(&mut stream, &mut decoder);
        assert_eq!(auth["type"], "auth");

        // Go silent. The server must close with 1001 once the TTL elapses.
        let frame = read_frame(&mut stream, &mut decoder);
        assert_eq!(
            frame.opcode, OP_CLOSE,
            "expected close frame for a dead peer"
        );
        let code = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
        assert_eq!(code, 1001, "dead-peer reap must use close code 1001");

        handle.stop();
    }

    #[test]
    fn heartbeat_ping_keeps_peer_alive() {
        let _guard = TEST_LOCK.lock().unwrap();
        let handle = start_server_with_ttl(TEST_TTL);
        let port = handle.port();
        let mut stream = tcp_connect(port);
        let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);

        let _ = http_upgrade(&mut stream, port);
        send_masked_text(
            &mut stream,
            r#"{"type":"auth","authToken":"integration-test-token"}"#,
        );
        let _ = read_text_frame(&mut stream, &mut decoder);

        // ~3× TTL of heartbeat traffic: the peer must NOT be reaped.
        for _ in 0..12 {
            send_masked_text(
                &mut stream,
                r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}"#,
            );
            let pong = read_text_frame(&mut stream, &mut decoder);
            assert_eq!(pong["data"]["kind"], "pong");
            std::thread::sleep(Duration::from_millis(80));
        }

        handle.stop();
    }

    #[test]
    fn rpc_frame_refreshes_last_seen() {
        let _guard = TEST_LOCK.lock().unwrap();
        let handle = start_server_with_ttl(TEST_TTL);
        let port = handle.port();
        let mut stream = tcp_connect(port);
        let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);

        let _ = http_upgrade(&mut stream, port);
        send_masked_text(
            &mut stream,
            r#"{"type":"auth","authToken":"integration-test-token"}"#,
        );
        let _ = read_text_frame(&mut stream, &mut decoder);

        // ~3× TTL of ordinary RPC traffic: the peer must NOT be reaped.
        for _ in 0..12 {
            send_masked_text(
                &mut stream,
                r#"{"type":"rpc","action":"runtime.ping","payload":{}}"#,
            );
            let rpc = read_text_frame(&mut stream, &mut decoder);
            assert_eq!(rpc["type"], "rpc");
            assert_eq!(rpc["ok"], true);
            std::thread::sleep(Duration::from_millis(80));
        }

        handle.stop();
    }
}
#[cfg(test)]
mod tdd_w094_tests {
    use super::*;

    fn cfg(token: &str) -> ChannelConfig {
        ChannelConfig {
            hostname: "127.0.0.1".to_string(),
            auth_token: token.to_string(),
            tls_config: None,
            allow_actions: None,
        }
    }
    fn decode_one(bytes: &[u8]) -> Frame {
        let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
        d.push(bytes);
        d.next_frame().expect("decode").expect("complete frame")
    }
    fn frame(op: u8, payload: &[u8]) -> Frame {
        Frame {
            fin: true,
            opcode: op,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn bind_ephemeral_loopback_reports_nonzero_and_configured_deadlines() {
        let s = ChannelServer::bind("127.0.0.1", 0, &cfg("tok-a")).expect("bind");
        let addr = s.local_addr().expect("addr");
        assert_eq!(addr.ip().to_string(), "127.0.0.1");
        assert_ne!(addr.port(), 0);
        assert_eq!(s.token.as_ref(), "tok-a");
        assert_eq!(s.conn.handler_deadline, HANDLER_DEADLINE);
        assert_eq!(s.conn.dead_peer_ttl, DEAD_PEER_TTL);
        assert_eq!(s.conn.write_timeout, WRITE_TIMEOUT);
        assert_eq!(HANDLER_DEADLINE, Duration::from_secs(330));
        assert!(HANDSHAKE_READ_TIMEOUT < HANDLER_DEADLINE && DEAD_PEER_TTL < HANDLER_DEADLINE);
    }

    #[test]
    fn second_bind_same_addr_fails_and_builder_replaces_deadline_and_bus() {
        let first = ChannelServer::bind("127.0.0.1", 0, &cfg("tok")).expect("first");
        let port = first.local_addr().unwrap().port();
        let err = ChannelServer::bind("127.0.0.1", port, &cfg("tok"))
            .err()
            .expect("second bind must fail");
        assert!(matches!(
            err.kind(),
            io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
        ));
        let bus = EventBus::with_defaults();
        let configured = ChannelServer::bind("127.0.0.1", 0, &cfg("tok"))
            .unwrap()
            .with_handler_deadline(Duration::from_millis(7))
            .with_event_bus(bus.clone());
        assert_eq!(configured.conn.handler_deadline, Duration::from_millis(7));
        // event_bus() must project the supplied bus (publish reachable via clone)
        let projected = configured.event_bus();
        assert_eq!(projected.subscriber_count(), bus.subscriber_count());
        let _ = first;
    }

    #[test]
    fn invalid_hostname_bind_is_error_not_panic() {
        let r = ChannelServer::bind("127.0.0.999", 0, &cfg("tok"));
        assert!(r.is_err(), "unresolvable host must error");
    }

    #[test]
    fn write_http_error_format() {
        let mut buf: Vec<u8> = Vec::new();
        write_http_error(&mut buf, 426, "WebSocket Upgrade Required").unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(
            s.starts_with("HTTP/1.1 426 WebSocket Upgrade Required\r\n"),
            "{s:?}"
        );
        assert!(s.contains("Content-Length: 31\r\n"), "{s:?}");
        assert!(s.ends_with("426 WebSocket Upgrade Required\n"), "{s:?}");
    }

    #[test]
    fn send_close_truncates_long_reason_and_caps_payload() {
        let mut buf: Vec<u8> = Vec::new();
        send_close(&mut buf, 1001, &"x".repeat(500));
        let f = decode_one(&buf);
        assert_eq!(f.opcode, OP_CLOSE);
        assert!(f.payload.len() <= 125, "len {}", f.payload.len());
        assert_eq!(u16::from_be_bytes([f.payload[0], f.payload[1]]), 1001);
        assert_eq!(&f.payload[2..], "x".repeat(123).as_bytes());
    }

    #[test]
    fn handle_frame_ping_binary_and_unknown_opcode() {
        let mut session = Session::new("tok".into());
        let mut frags = None;
        let mut buf: Vec<u8> = Vec::new();
        assert!(handle_frame(&mut buf, &frame(OP_PING, b"hi"), &mut session, &mut frags).unwrap());
        let f = decode_one(&buf);
        assert_eq!(f.opcode, OP_PONG);
        assert_eq!(f.payload, b"hi");
        buf.clear();
        assert!(handle_frame(&mut buf, &frame(OP_PONG, b""), &mut session, &mut frags).unwrap());
        assert!(buf.is_empty());
        buf.clear();
        assert!(!handle_frame(
            &mut buf,
            &frame(OP_BINARY, b"\x00"),
            &mut session,
            &mut frags
        )
        .unwrap());
        let f = decode_one(&buf);
        assert_eq!(f.opcode, OP_CLOSE);
        assert_eq!(
            u16::from_be_bytes([f.payload[0], f.payload[1]]),
            CLOSE_UNSUPPORTED_DATA
        );
        buf.clear();
        assert!(!handle_frame(&mut buf, &frame(0x0f, b""), &mut session, &mut frags).unwrap());
        let f = decode_one(&buf);
        assert_eq!(
            u16::from_be_bytes([f.payload[0], f.payload[1]]),
            CLOSE_PROTOCOL_ERROR
        );
    }

    #[test]
    fn handle_frame_close_echoes_and_continuation_without_start_closes() {
        let mut session = Session::new("tok".into());
        let mut frags = None;
        let mut buf: Vec<u8> = Vec::new();
        let payload = [0x03, 0xe8];
        assert!(!handle_frame(
            &mut buf,
            &frame(OP_CLOSE, &payload),
            &mut session,
            &mut frags
        )
        .unwrap());
        let f = decode_one(&buf);
        assert_eq!(f.opcode, OP_CLOSE);
        assert_eq!(f.payload, payload.to_vec());
        buf.clear();
        assert!(!handle_frame(
            &mut buf,
            &frame(OP_CONTINUATION, b"orphan"),
            &mut session,
            &mut frags
        )
        .unwrap());
        let f = decode_one(&buf);
        assert_eq!(
            u16::from_be_bytes([f.payload[0], f.payload[1]]),
            CLOSE_PROTOCOL_ERROR
        );
    }

    #[test]
    fn handle_frame_fragmented_text_then_auth_succeeds_after_reassembly() {
        let mut session = Session::new("tok".into());
        let mut frags = None;
        let mut buf: Vec<u8> = Vec::new();
        let mut first = frame(OP_TEXT, b"{\"type\":\"auth\",\"authToken\":\"to");
        first.fin = false;
        assert!(handle_frame(&mut buf, &first, &mut session, &mut frags).unwrap());
        assert!(buf.is_empty());
        assert!(frags.is_some());
        assert!(handle_frame(
            &mut buf,
            &frame(OP_CONTINUATION, b"k\"}"),
            &mut session,
            &mut frags
        )
        .unwrap());
        let f = decode_one(&buf);
        assert_eq!(f.opcode, OP_TEXT);
        let v: serde_json::Value = serde_json::from_slice(&f.payload).unwrap();
        assert_eq!(v["type"], "auth");
        assert_eq!(v["ok"], true);
    }

    #[test]
    fn write_outcome_orders_replies_before_events() {
        let outcome = SessionOutcome {
            replies: vec!["{\"r\":1}".into(), "{\"r\":2}".into()],
            events: vec!["{\"e\":1}".into()],
            close: None,
        };
        let mut buf: Vec<u8> = Vec::new();
        write_outcome(&mut buf, &outcome).unwrap();
        let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
        d.push(&buf);
        let mut got = Vec::new();
        while let Some(f) = d.next_frame().unwrap() {
            got.push(String::from_utf8(f.payload).unwrap());
        }
        assert_eq!(got, vec!["{\"r\":1}", "{\"r\":2}", "{\"e\":1}"]);
    }

    #[test]
    fn spawned_server_accepts_upgrade_and_auth_on_loopback() {
        let handle = ChannelServer::bind("127.0.0.1", 0, &cfg("spawn-tok"))
            .unwrap()
            .spawn()
            .unwrap();
        let port = handle.port();
        assert_ne!(port, 0);
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        stream.write_all(format!("GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").as_bytes()).unwrap();
        let mut resp = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0);
            resp.extend_from_slice(&chunk[..n]);
            if resp.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        assert!(
            String::from_utf8(resp.clone()).unwrap().contains("101"),
            "{resp:?}"
        );
        stream
            .write_all(&encode_frame(
                OP_TEXT,
                b"{\"type\":\"auth\",\"authToken\":\"spawn-tok\"}",
                Some([1, 2, 3, 4]),
            ))
            .unwrap();
        let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
        let f = loop {
            if let Some(f) = d.next_frame().unwrap() {
                break f;
            }
            let n = stream.read(&mut chunk).unwrap();
            d.push(&chunk[..n]);
        };
        let v: serde_json::Value = serde_json::from_slice(&f.payload).unwrap();
        assert_eq!(v, serde_json::json!({"type":"auth","ok":true}));
        handle.stop();
    }
}
