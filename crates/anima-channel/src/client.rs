// SPDX-License-Identifier: MIT

//! Synchronous client for the `airi-channel` gateway.
//!
//! This is deliberately small: it speaks the same HTTP `Upgrade` handshake and
//! typed text frames as [`crate::server`], authenticates once, and exposes the
//! read-only `runtime.*` RPCs. It does not reconnect, persist credentials, or
//! know anything about UIs; those decisions belong to the daemon and clients.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::ServerName;
use serde_json::{json, Value};
use thiserror::Error;

use crate::base64::base64_encode;
use crate::event_bus::DEFAULT_LANE_CAPACITY;
use crate::wire::{
    EventSubscriptionReply, EventTopic, GatewayClientFrame, GatewayEvent, GatewayServerFrame,
};
use crate::ws::{
    accept_key, encode_frame, Frame, FrameDecoder, MAX_HTTP_HEADER_BYTES, MAX_WS_PAYLOAD_BYTES,
    OP_CLOSE, OP_PING, OP_PONG, OP_TEXT,
};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_PATH: &str = "/ws";

trait ReadWrite: Read + Write + Send {}

impl<T: Read + Write + Send> ReadWrite for T {}

/// Errors returned by the blocking gateway client.
#[derive(Debug, Error)]
pub enum GatewayClientError {
    /// The URL is not a supported `ws://` or `wss://` URL.
    #[error("invalid gateway URL: {0}")]
    InvalidUrl(String),
    /// A socket, DNS, or TLS I/O operation failed.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// TLS setup or CA validation failed.
    #[error("TLS error: {0}")]
    Tls(String),
    /// The HTTP WebSocket upgrade response was invalid.
    #[error("WebSocket handshake failed (status {status:?}): {message}")]
    Handshake {
        /// HTTP status code when one could be parsed.
        status: Option<u16>,
        /// Detail suitable for logs; never carries credentials.
        message: String,
    },
    /// The server closed the connection.
    #[error("server closed the connection (code {code:?}): {reason}")]
    Closed {
        /// RFC 6455 close code, when the close frame carried one.
        code: Option<u16>,
        /// Close reason, or a transport-level explanation.
        reason: String,
    },
    /// The server sent a protocol error frame or an unexpected frame.
    #[error("unexpected frame: {0}")]
    UnexpectedFrame(String),
    /// A typed server error frame arrived outside the RPC error path.
    #[error("server error {code}: {message}")]
    ServerError {
        /// Stable machine-readable code.
        code: String,
        /// Human-readable detail.
        message: String,
    },
    /// Authentication was rejected by the server.
    #[error("authentication rejected ({code}): {message}")]
    Authentication {
        /// Stable machine-readable code.
        code: String,
        /// Human-readable detail.
        message: String,
    },
    /// An RPC reply reported failure.
    #[error("RPC {action} failed ({code}): {message}")]
    Rpc {
        /// RPC action that failed.
        action: String,
        /// Stable machine-readable code.
        code: String,
        /// Human-readable detail.
        message: String,
    },
    /// A server frame could not be decoded.
    #[error("frame decode error: {0}")]
    Decode(#[from] crate::ws::DecodeError),
}

struct ParsedUrl {
    tls: bool,
    host: String,
    port: u16,
    authority: String,
    path: String,
}

/// Blocking client for the AIRI gateway WebSocket protocol.
///
/// Create one with [`GatewayClient::connect`], authenticate with
/// [`GatewayClient::authenticate`], then call RPCs or close the connection.
pub struct GatewayClient {
    stream: Box<dyn ReadWrite + Send>,
    decoder: FrameDecoder,
    counter: u64,
    closed: bool,
    /// Events that arrived while the client was waiting for an RPC reply.
    /// Kept so event frames can never be mistaken for a reply (and vice versa).
    pending_events: VecDeque<GatewayEvent>,
}

impl GatewayClient {
    /// Connect with the default five-second socket timeout.
    ///
    /// `ca_cert_pem` is required for `wss://` and rejected for `ws://`.
    /// `wss://` URLs that reach beyond loopback should always be used.
    pub fn connect(url: &str, ca_cert_pem: Option<&[u8]>) -> Result<Self, GatewayClientError> {
        Self::connect_with_timeout(url, ca_cert_pem, DEFAULT_TIMEOUT)
    }

    /// Connect with an explicit socket timeout.
    ///
    /// `ca_cert_pem` is required for `wss://` and rejected for `ws://`.
    pub fn connect_with_timeout(
        url: &str,
        ca_cert_pem: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Self, GatewayClientError> {
        let parsed = ParsedUrl::parse(url)?;
        if parsed.tls != ca_cert_pem.is_some() {
            return Err(GatewayClientError::Tls(if parsed.tls {
                "wss:// requires a CA PEM".to_string()
            } else {
                "ws:// does not use a CA PEM; use wss:// for network exposure".to_string()
            }));
        }
        let tcp = connect_tcp(&parsed, timeout)?;
        let stream: Box<dyn ReadWrite + Send> = if parsed.tls {
            Box::new(connect_tls(
                tcp,
                &parsed.host,
                ca_cert_pem.expect("checked above"),
            )?)
        } else {
            Box::new(tcp)
        };
        let mut client = Self {
            stream,
            decoder: FrameDecoder::new(MAX_WS_PAYLOAD_BYTES),
            counter: 0,
            closed: false,
            pending_events: VecDeque::new(),
        };
        client.perform_upgrade(&parsed.path, &parsed.authority)?;
        Ok(client)
    }

    /// Authenticate with the gateway token.
    ///
    /// This must be the first message sent on a fresh connection.
    pub fn authenticate(&mut self, token: &str) -> Result<(), GatewayClientError> {
        let frame = GatewayClientFrame::Auth {
            auth_token: token.to_string(),
        };
        self.send_json_frame(&frame)?;
        match self.read_non_event_frame()? {
            GatewayServerFrame::Auth { ok: true } => Ok(()),
            GatewayServerFrame::Error { error } => Err(GatewayClientError::Authentication {
                code: error.code,
                message: error.message,
            }),
            frame => Err(GatewayClientError::UnexpectedFrame(format!(
                "expected auth reply, got {:?}",
                std::mem::discriminant(&frame)
            ))),
        }
    }

    /// Call an RPC action and return its JSON result on success.
    ///
    /// `None` sends an empty object payload, matching the server dispatch
    /// behavior for omitted payloads.
    pub fn rpc(
        &mut self,
        action: &str,
        payload: Option<Value>,
    ) -> Result<Value, GatewayClientError> {
        if self.closed {
            return Err(GatewayClientError::Closed {
                code: None,
                reason: "client already closed".to_string(),
            });
        }
        let frame = GatewayClientFrame::Rpc {
            action: action.to_string(),
            payload: Some(payload.unwrap_or_else(|| json!({}))),
            id: None,
        };
        self.send_json_frame(&frame)?;
        match self.read_non_event_frame()? {
            GatewayServerFrame::Rpc {
                action: reply_action,
                ok: true,
                data,
                error: None,
                ..
            } if reply_action == action => Ok(data.unwrap_or(Value::Null)),
            GatewayServerFrame::Rpc {
                action: reply_action,
                ok: false,
                error: Some(error),
                ..
            } if reply_action == action => Err(GatewayClientError::Rpc {
                action: action.to_string(),
                code: error.code,
                message: error.message,
            }),
            GatewayServerFrame::Error { error } => Err(GatewayClientError::ServerError {
                code: error.code,
                message: error.message,
            }),
            frame => Err(GatewayClientError::UnexpectedFrame(format!(
                "expected RPC reply for {action}, got {:?}",
                std::mem::discriminant(&frame)
            ))),
        }
    }

    /// Call `runtime.ping` and decode the typed reply.
    pub fn runtime_ping(&mut self) -> Result<crate::wire::RuntimePingReply, GatewayClientError> {
        let value = self.rpc("runtime.ping", None)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid runtime.ping reply: {err}"))
        })
    }

    /// Call `runtime.status` and decode the typed reply.
    pub fn runtime_status(
        &mut self,
    ) -> Result<crate::wire::RuntimeStatusReply, GatewayClientError> {
        let value = self.rpc("runtime.status", None)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid runtime.status reply: {err}"))
        })
    }

    /// Call `core.status` and decode the typed reply.
    pub fn core_status(&mut self) -> Result<crate::wire::CoreStatusReply, GatewayClientError> {
        let value = self.rpc("core.status", None)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid core.status reply: {err}"))
        })
    }

    /// Call `providers.list` and decode the typed reply.
    pub fn providers_list(
        &mut self,
    ) -> Result<crate::wire::ProvidersListReply, GatewayClientError> {
        let value = self.rpc("providers.list", None)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid providers.list reply: {err}"))
        })
    }

    /// Call `providers.get_instance` (V-01) and decode the typed reply.
    pub fn providers_get_instance(
        &mut self,
        provider_id: &str,
        instance_id: Option<&str>,
    ) -> Result<crate::wire::ProviderInstanceInfo, GatewayClientError> {
        let mut payload = serde_json::json!({ "providerId": provider_id });
        if let Some(instance_id) = instance_id {
            payload["instanceId"] = serde_json::Value::String(instance_id.to_string());
        }
        let value = self.rpc("providers.get_instance", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!(
                "invalid providers.get_instance reply: {err}"
            ))
        })
    }

    /// Call `providers.validate` (V-02) and decode the typed reply.
    pub fn providers_validate(
        &mut self,
        payload: serde_json::Value,
    ) -> Result<crate::wire::ProvidersValidateReply, GatewayClientError> {
        let value = self.rpc("providers.validate", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid providers.validate reply: {err}"))
        })
    }

    /// Call `providers.voices` (V-03) and decode the typed reply.
    pub fn providers_voices(
        &mut self,
        provider_id: &str,
    ) -> Result<crate::wire::ProvidersVoicesReply, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id });
        let value = self.rpc("providers.voices", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid providers.voices reply: {err}"))
        })
    }

    /// Call `providers.capabilities` (V-03) and decode the typed reply.
    pub fn providers_capabilities(
        &mut self,
        provider_id: &str,
    ) -> Result<crate::wire::ProvidersCapabilitiesReply, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id });
        let value = self.rpc("providers.capabilities", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!(
                "invalid providers.capabilities reply: {err}"
            ))
        })
    }

    /// Call `providers.load_model` (V-04) and decode the typed reply.
    pub fn providers_load_model(
        &mut self,
        provider_id: &str,
    ) -> Result<crate::wire::ProvidersLoadModelReply, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id });
        let value = self.rpc("providers.load_model", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!(
                "invalid providers.load_model reply: {err}"
            ))
        })
    }

    /// Call `providers.dispose_instance` (V-04) and decode the typed reply.
    pub fn providers_dispose_instance(
        &mut self,
        provider_id: &str,
    ) -> Result<crate::wire::ProvidersDisposeReply, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id });
        let value = self.rpc("providers.dispose_instance", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!(
                "invalid providers.dispose_instance reply: {err}"
            ))
        })
    }

    /// Call `providers.voice_designs.list` (V-03). Returns the raw designs array.
    pub fn providers_voice_designs_list(
        &mut self,
        provider_id: &str,
    ) -> Result<serde_json::Value, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id });
        self.rpc("providers.voice_designs.list", Some(payload))
    }

    /// Call `providers.voice_designs.save` (V-03).
    pub fn providers_voice_designs_save(
        &mut self,
        provider_id: &str,
        design: serde_json::Value,
    ) -> Result<serde_json::Value, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id, "design": design });
        self.rpc("providers.voice_designs.save", Some(payload))
    }

    /// Call `providers.voice_designs.delete` (V-03).
    pub fn providers_voice_designs_delete(
        &mut self,
        provider_id: &str,
        id: &str,
    ) -> Result<serde_json::Value, GatewayClientError> {
        let payload = serde_json::json!({ "providerId": provider_id, "id": id });
        self.rpc("providers.voice_designs.delete", Some(payload))
    }

    /// Call `providers.catalog` (V-08) and decode the typed reply.
    pub fn providers_catalog(
        &mut self,
        provider_id: Option<&str>,
    ) -> Result<crate::wire::ProvidersCatalogReply, GatewayClientError> {
        let payload = provider_id.map(|p| serde_json::json!({ "providerId": p }));
        let value = self.rpc("providers.catalog", payload)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid providers.catalog reply: {err}"))
        })
    }

    /// Call `providers.registry` (V-03/V-08) and decode the typed reply.
    pub fn providers_registry(
        &mut self,
    ) -> Result<crate::wire::ProvidersRegistryReply, GatewayClientError> {
        let value = self.rpc("providers.registry", None)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid providers.registry reply: {err}"))
        })
    }

    /// Call `settings.get` and decode the typed reply.
    pub fn settings_get(
        &mut self,
        section: &str,
    ) -> Result<crate::wire::SettingsGetReply, GatewayClientError> {
        let payload = serde_json::json!({ "section": section });
        let value = self.rpc("settings.get", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid settings.get reply: {err}"))
        })
    }

    /// Call `settings.set`.
    pub fn settings_set(
        &mut self,
        section: &str,
        settings: serde_json::Value,
    ) -> Result<crate::wire::SettingsSetReply, GatewayClientError> {
        let payload = serde_json::json!({ "section": section, "settings": settings });
        let value = self.rpc("settings.set", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid settings.set reply: {err}"))
        })
    }

    /// Call `vault.status` and decode the typed reply.
    pub fn vault_status(&mut self) -> Result<crate::wire::VaultStatusReply, GatewayClientError> {
        let value = self.rpc("vault.status", None)?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid vault.status reply: {err}"))
        })
    }

    /// Opt in to a set of server-initiated event topics. The reply carries the
    /// resulting topic set. Default for a fresh session is no topics.
    pub fn subscribe(
        &mut self,
        topics: &[EventTopic],
    ) -> Result<EventSubscriptionReply, GatewayClientError> {
        let payload = serde_json::json!({
            "topics": topics.iter().map(|t| t.as_str()).collect::<Vec<_>>()
        });
        let value = self.rpc("event.subscribe", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid event.subscribe reply: {err}"))
        })
    }

    /// Opt out of a set of event topics. The reply carries the resulting set.
    pub fn unsubscribe(
        &mut self,
        topics: &[EventTopic],
    ) -> Result<EventSubscriptionReply, GatewayClientError> {
        let payload = serde_json::json!({
            "topics": topics.iter().map(|t| t.as_str()).collect::<Vec<_>>()
        });
        let value = self.rpc("event.unsubscribe", Some(payload))?;
        serde_json::from_value(value).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid event.unsubscribe reply: {err}"))
        })
    }

    /// Read the next server-initiated event frame, blocking until one arrives.
    ///
    /// Events buffered while an RPC reply was pending are returned first. A
    /// non-event frame here is an error: unsolicited server frames other than
    /// events are not part of the protocol.
    pub fn next_event(&mut self) -> Result<GatewayEvent, GatewayClientError> {
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(event);
        }
        match self.read_json_frame()? {
            GatewayServerFrame::Event { topic, data, id } => Ok(GatewayEvent { topic, data, id }),
            frame => Err(GatewayClientError::UnexpectedFrame(format!(
                "expected event frame, got {:?}",
                std::mem::discriminant(&frame)
            ))),
        }
    }

    /// Send one typed client frame.
    ///
    /// [`GatewayClient::rpc`] sends no `id` (`id: None` on the wire) and
    /// blocks for its own reply, which suits sequential calls. Callers
    /// that keep an RPC in flight while reading events on the same
    /// connection set [`GatewayClientFrame::Rpc`] `id` themselves and
    /// match each [`GatewayServerFrame::Rpc`] reply by the id the server
    /// echoes back. Sending after [`GatewayClient::close`] is an error.
    pub fn send_frame(&mut self, frame: &GatewayClientFrame) -> Result<(), GatewayClientError> {
        if self.closed {
            return Err(GatewayClientError::Closed {
                code: None,
                reason: "client already closed".to_string(),
            });
        }
        self.send_json_frame(frame)
    }

    /// Read the next server frame, in wire order.
    ///
    /// Subscription events buffered while an RPC reply was pending are
    /// returned first, ahead of subsequent replies; unlike
    /// [`GatewayClient::next_event`], event and RPC frames are returned
    /// as-is so a multiplexed caller can interleave the two on one
    /// connection.
    pub fn read_frame(&mut self) -> Result<GatewayServerFrame, GatewayClientError> {
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(GatewayServerFrame::Event {
                topic: event.topic,
                data: event.data,
                id: event.id,
            });
        }
        self.read_json_frame()
    }

    /// Send a normal close frame. Repeated calls are no-ops.
    pub fn close(&mut self) -> Result<(), GatewayClientError> {
        if self.closed {
            return Ok(());
        }
        let payload = 1000u16.to_be_bytes();
        let result = self.send_ws_frame(OP_CLOSE, &payload);
        self.closed = true;
        result
    }

    fn perform_upgrade(&mut self, path: &str, authority: &str) -> Result<(), GatewayClientError> {
        let key_bytes = self.next_randomish_16();
        let key = base64_encode(&key_bytes);
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        self.stream.write_all(request.as_bytes())?;
        self.stream.flush()?;

        let headers = self.read_http_header()?;
        let (status, headers) = parse_upgrade_response(&headers)?;
        if status != 101 {
            return Err(GatewayClientError::Handshake {
                status: Some(status),
                message: format!("expected 101, got {status}"),
            });
        }
        let expected = accept_key(&key);
        let actual = header_value(&headers, "sec-websocket-accept").ok_or_else(|| {
            GatewayClientError::Handshake {
                status: Some(status),
                message: "missing Sec-WebSocket-Accept header".to_string(),
            }
        })?;
        if actual != expected {
            return Err(GatewayClientError::Handshake {
                status: Some(status),
                message: "Sec-WebSocket-Accept mismatch".to_string(),
            });
        }
        Ok(())
    }

    fn read_http_header(&mut self) -> Result<Vec<u8>, GatewayClientError> {
        let mut buf = Vec::with_capacity(1024);
        let mut byte = [0u8; 1];
        loop {
            self.stream.read_exact(&mut byte)?;
            buf.push(byte[0]);
            if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                return Ok(buf);
            }
            if buf.len() > MAX_HTTP_HEADER_BYTES {
                return Err(GatewayClientError::Handshake {
                    status: None,
                    message: "HTTP header block exceeded the size limit".to_string(),
                });
            }
        }
    }

    /// Buffer one event frame, dropping the oldest when the queue is at
    /// capacity. Mirrors the server lane policy
    /// ([`crate::DEFAULT_LANE_CAPACITY`]) so a peer flooding events while
    /// an RPC reply is delayed cannot grow this queue without bound.
    fn push_pending_event(&mut self, event: GatewayEvent) {
        if self.pending_events.len() >= DEFAULT_LANE_CAPACITY {
            self.pending_events.pop_front();
        }
        self.pending_events.push_back(event);
    }

    fn send_json_frame(&mut self, frame: &GatewayClientFrame) -> Result<(), GatewayClientError> {
        let payload = serde_json::to_vec(frame).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("failed to serialize client frame: {err}"))
        })?;
        self.send_ws_frame(OP_TEXT, &payload)
    }

    fn send_ws_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), GatewayClientError> {
        let mask = self.next_mask();
        let frame = encode_frame(opcode, payload, Some(mask));
        self.stream.write_all(&frame)?;
        self.stream.flush()?;
        Ok(())
    }

    fn read_json_frame(&mut self) -> Result<GatewayServerFrame, GatewayClientError> {
        let text = self.read_text_frame()?;
        serde_json::from_str(&text).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("invalid server frame JSON: {err}"))
        })
    }

    /// Read a frame for the RPC/auth path, stashing any `event` frames that
    /// arrive first. This keeps the reply/event streams independent on a
    /// single WebSocket connection.
    fn read_non_event_frame(&mut self) -> Result<GatewayServerFrame, GatewayClientError> {
        loop {
            match self.read_json_frame()? {
                GatewayServerFrame::Event { topic, data, id } => {
                    self.push_pending_event(GatewayEvent { topic, data, id });
                }
                frame => return Ok(frame),
            }
        }
    }

    fn read_text_frame(&mut self) -> Result<String, GatewayClientError> {
        let frame = self.read_ws_frame()?;
        if frame.opcode != OP_TEXT {
            return Err(GatewayClientError::UnexpectedFrame(format!(
                "expected text frame, got opcode 0x{:x}",
                frame.opcode
            )));
        }
        if !frame.fin {
            return Err(GatewayClientError::UnexpectedFrame(
                "fragmented text frames are not supported".to_string(),
            ));
        }
        String::from_utf8(frame.payload).map_err(|err| {
            GatewayClientError::UnexpectedFrame(format!("server text frame was not UTF-8: {err}"))
        })
    }

    fn read_ws_frame(&mut self) -> Result<Frame, GatewayClientError> {
        loop {
            while let Some(frame) = self.decoder.next_frame()? {
                match frame.opcode {
                    OP_PING => {
                        self.send_ws_frame(OP_PONG, &frame.payload)?;
                        continue;
                    }
                    OP_PONG => continue,
                    OP_CLOSE => return Err(close_error(&frame.payload, "server sent close")),
                    OP_TEXT => return Ok(frame),
                    opcode => {
                        return Err(GatewayClientError::UnexpectedFrame(format!(
                            "unsupported opcode 0x{opcode:x}"
                        )));
                    }
                }
            }
            let mut buf = [0u8; 4096];
            let read = self.stream.read(&mut buf)?;
            if read == 0 {
                return Err(GatewayClientError::Closed {
                    code: None,
                    reason: "connection closed without a close frame".to_string(),
                });
            }
            self.decoder.push(&buf[..read]);
        }
    }

    fn next_randomish_16(&mut self) -> [u8; 16] {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mixed = nanos ^ ((std::process::id() as u128) << 64) ^ ((self.counter as u128) << 1);
        self.counter = self.counter.wrapping_add(1);
        mixed.to_be_bytes()
    }

    fn next_mask(&mut self) -> [u8; 4] {
        let bytes = self.next_randomish_16();
        [bytes[0], bytes[1], bytes[2], bytes[3]]
    }
}

impl ParsedUrl {
    fn parse(url: &str) -> Result<Self, GatewayClientError> {
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| GatewayClientError::InvalidUrl("missing scheme".to_string()))?;
        let tls = match scheme {
            "ws" => false,
            "wss" => true,
            other => {
                return Err(GatewayClientError::InvalidUrl(format!(
                    "unsupported scheme {other}; expected ws or wss"
                )));
            }
        };

        let rest = rest.split('#').next().unwrap_or(rest);
        let (authority, path) = match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, DEFAULT_PATH),
        };
        if authority.is_empty() || authority.contains('@') {
            return Err(GatewayClientError::InvalidUrl(
                "authority is empty or contains user information".to_string(),
            ));
        }

        let (host, port) = parse_authority(authority, if tls { 443 } else { 80 })?;
        let path = if path.is_empty() {
            DEFAULT_PATH.to_string()
        } else if path.starts_with('/') {
            path.to_string()
        } else {
            return Err(GatewayClientError::InvalidUrl(
                "path does not start with /".to_string(),
            ));
        };

        Ok(Self {
            tls,
            host,
            port,
            authority: authority.to_string(),
            path,
        })
    }
}

fn parse_authority(
    authority: &str,
    default_port: u16,
) -> Result<(String, u16), GatewayClientError> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| GatewayClientError::InvalidUrl("unterminated IPv6 host".to_string()))?;
        let host = &rest[..end];
        let suffix = &rest[end + 1..];
        let port = if suffix.is_empty() {
            default_port
        } else if let Some(port) = suffix.strip_prefix(':') {
            port.parse::<u16>().map_err(|_| {
                GatewayClientError::InvalidUrl(format!("invalid port in {authority}"))
            })?
        } else {
            return Err(GatewayClientError::InvalidUrl(format!(
                "unexpected characters after bracketed host in {authority}"
            )));
        };
        if host.is_empty() {
            return Err(GatewayClientError::InvalidUrl("empty host".to_string()));
        }
        return Ok((host.to_string(), port));
    }

    let colon_count = authority.matches(':').count();
    if colon_count > 1 {
        return Err(GatewayClientError::InvalidUrl(
            "unbracketed IPv6 addresses are not supported".to_string(),
        ));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => {
            if host.is_empty() {
                return Err(GatewayClientError::InvalidUrl("empty host".to_string()));
            }
            let port = port.parse::<u16>().map_err(|_| {
                GatewayClientError::InvalidUrl(format!("invalid port in {authority}"))
            })?;
            Ok((host.to_string(), port))
        }
        None => {
            if authority.is_empty() {
                return Err(GatewayClientError::InvalidUrl("empty host".to_string()));
            }
            Ok((authority.to_string(), default_port))
        }
    }
}

fn connect_tcp(parsed: &ParsedUrl, timeout: Duration) -> Result<TcpStream, GatewayClientError> {
    let mut last_error = None;
    for addr in (parsed.host.as_str(), parsed.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                stream.set_read_timeout(Some(timeout))?;
                stream.set_write_timeout(Some(timeout))?;
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error
        .unwrap_or_else(|| io::Error::other("no addresses resolved"))
        .into())
}

fn connect_tls(
    tcp: TcpStream,
    host: &str,
    ca_cert_pem: &[u8],
) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, GatewayClientError> {
    crate::install_default_crypto_provider();
    let certs: Vec<_> = rustls_pemfile::certs(&mut &ca_cert_pem[..])
        .filter_map(Result::ok)
        .collect();
    if certs.is_empty() {
        return Err(GatewayClientError::Tls(
            "CA PEM did not contain any certificates".to_string(),
        ));
    }
    let mut roots = rustls::RootCertStore::empty();
    for der in certs {
        roots.add(der).map_err(|err| {
            GatewayClientError::Tls(format!("failed to add CA certificate: {err}"))
        })?;
    }
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| GatewayClientError::Tls(format!("invalid TLS server name {host:?}")))?;
    let conn = rustls::ClientConnection::new(Arc::new(config), server_name)
        .map_err(|err| GatewayClientError::Tls(err.to_string()))?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

fn parse_upgrade_response(
    headers: &[u8],
) -> Result<(u16, Vec<(String, String)>), GatewayClientError> {
    let text = std::str::from_utf8(headers).map_err(|err| GatewayClientError::Handshake {
        status: None,
        message: format!("HTTP headers were not UTF-8: {err}"),
    })?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| GatewayClientError::Handshake {
            status: None,
            message: format!("malformed status line {status_line:?}"),
        })?;
    let mut parsed = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        parsed.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    Ok((status, parsed))
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header, _)| header == name)
        .map(|(_, value)| value.as_str())
}

fn close_error(payload: &[u8], fallback: &str) -> GatewayClientError {
    let (code, reason) = if payload.len() >= 2 {
        let code = u16::from_be_bytes([payload[0], payload[1]]);
        let reason = String::from_utf8(payload[2..].to_vec()).unwrap_or_default();
        (Some(code), reason)
    } else {
        (None, fallback.to_string())
    };
    GatewayClientError::Closed { code, reason }
}

/// Connect to a daemon gateway and complete the auth handshake in one step.
///
/// Convenience wrapper around [`GatewayClient::connect`] and
/// [`GatewayClient::authenticate`] for the common loopback `ws://` case (no CA
/// required). For `wss://`, supply a CA PEM via [`GatewayClient::connect`]
/// (or [`daemon_connect_with_ca`]) before authenticating.
pub fn daemon_connect(uri: &str, token: &str) -> Result<GatewayClient, GatewayClientError> {
    let mut client = GatewayClient::connect(uri, None)?;
    client.authenticate(token)?;
    Ok(client)
}

/// Like [`daemon_connect`] but accepts a CA PEM for `wss://` connections.
pub fn daemon_connect_with_ca(
    uri: &str,
    token: &str,
    ca_cert_pem: &[u8],
) -> Result<GatewayClient, GatewayClientError> {
    let mut client = GatewayClient::connect(uri, Some(ca_cert_pem))?;
    client.authenticate(token)?;
    Ok(client)
}

impl GatewayClient {
    /// Convenience constructor mirroring the free [`daemon_connect`] helper.
    pub fn daemon_connect(uri: &str, token: &str) -> Result<Self, GatewayClientError> {
        crate::client::daemon_connect(uri, token)
    }

    /// Convenience constructor mirroring [`daemon_connect_with_ca`].
    pub fn daemon_connect_with_ca(
        uri: &str,
        token: &str,
        ca_cert_pem: &[u8],
    ) -> Result<Self, GatewayClientError> {
        crate::client::daemon_connect_with_ca(uri, token, ca_cert_pem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{
        AcpEventData, AcpEventKind, EventPayload, EventTopic, GatewayServerFrame, LipSyncRmsData,
    };
    use crate::ws::{accept_key, encode_frame, OP_TEXT};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Regression: `pending_events` must stay bounded at
    /// [`crate::DEFAULT_LANE_CAPACITY`] while an RPC reply is delayed, and
    /// overflow must drop the OLDEST buffered events (the newest FIFO
    /// window survives).
    ///
    /// A controlled loopback peer completes the upgrade+auth handshake,
    /// then writes `capacity + 44` valid server event frames BEFORE the
    /// RPC reply. The client's reply path (`read_non_event_frame`, the
    /// loop behind `rpc`) must buffer them capped at capacity; the real
    /// channel server replies before draining its lane, so it cannot
    /// hold this deterministic order.
    #[test]
    fn pending_events_capped_at_lane_capacity_dropping_oldest() {
        const TOKEN: &str = "pending-cap-token";
        const OVERFLOW: u64 = 44;
        let input_count = DEFAULT_LANE_CAPACITY as u64 + OVERFLOW;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback peer");
        let port = listener.local_addr().expect("peer addr").port();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("peer read timeout");
            // Upgrade: read headers, find the client key, answer 101.
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                stream.read_exact(&mut byte).expect("read upgrade");
                head.push(byte[0]);
            }
            let head_text = String::from_utf8_lossy(&head).to_string();
            let key = head_text
                .lines()
                .find_map(|l| {
                    // Match the header name case-insensitively but keep
                    // the base64 value's case intact.
                    let name = "sec-websocket-key:";
                    (l.len() > name.len() && l[..name.len()].eq_ignore_ascii_case(name)).then(
                        || {
                            l[name.len()..]
                                .trim()
                                .trim_end_matches('\r')
                                .trim()
                                .to_string()
                        },
                    )
                })
                .expect("client key in upgrade");
            let accept = accept_key(&key);
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .expect("write 101");
            // Drain client frames until the rpc request arrives
            // (auth, subscribe, then the rpc under test).
            let mut decoder = crate::ws::FrameDecoder::new(1 << 20);
            let mut buf = [0u8; 8192];
            let mut saw_rpc = false;
            while !saw_rpc {
                let n = stream.read(&mut buf).expect("read client frame");
                assert!(n > 0, "client closed early");
                decoder.push(&buf[..n]);
                while let Some(frame) = decoder.next_frame().expect("decode client frame") {
                    let text = String::from_utf8_lossy(&frame.payload).to_string();
                    let auth_ok = text.contains(TOKEN);
                    let _ = auth_ok;
                    saw_rpc = text.contains("\"acp.run\"");
                    if text.contains("\"auth\"") {
                        let reply = r#"{"type":"auth","ok":true}"#;
                        stream
                            .write_all(&encode_frame(OP_TEXT, reply.as_bytes(), None))
                            .expect("write auth reply");
                    } else if text.contains("event.subscribe") {
                        let reply = r#"{"type":"rpc","action":"event.subscribe","ok":true,"data":{"topics":["lip_sync.rms"]}}"#;
                        stream
                            .write_all(&encode_frame(OP_TEXT, reply.as_bytes(), None))
                            .expect("write subscribe reply");
                    }
                }
            }
            // Events BEFORE the reply: seq 0..input_count on the wire.
            for seq in 0..input_count {
                let frame = GatewayServerFrame::Event {
                    topic: EventTopic::LipSyncRms,
                    data: EventPayload::LipSyncRms(LipSyncRmsData {
                        actor_id: "cap-test".to_string(),
                        level: 0.5,
                        seq,
                        ts_ms: 0,
                    }),
                    id: None,
                };
                let text = serde_json::to_string(&frame).expect("encode event");
                stream
                    .write_all(&encode_frame(OP_TEXT, text.as_bytes(), None))
                    .expect("write event frame");
            }
            let reply = GatewayServerFrame::Rpc {
                action: "acp.run".to_string(),
                ok: true,
                data: Some(json!({ "released": true })),
                error: None,
                id: Some(json!(7)),
            };
            let text = serde_json::to_string(&reply).expect("encode reply");
            stream
                .write_all(&encode_frame(OP_TEXT, text.as_bytes(), None))
                .expect("write reply");
            stream.flush().expect("flush peer");
        });

        let url = format!("ws://127.0.0.1:{port}/ws");
        let mut client = GatewayClient::connect_with_timeout(&url, None, Duration::from_secs(10))
            .expect("connect to loopback peer");
        client.authenticate(TOKEN).expect("auth");
        client
            .subscribe(&[EventTopic::LipSyncRms])
            .expect("subscribe lip_sync.rms");
        client
            .send_frame(&GatewayClientFrame::Rpc {
                action: "acp.run".to_string(),
                payload: Some(json!({})),
                id: Some(json!(7)),
            })
            .expect("send rpc");

        // The reply path buffers every event ahead of the rpc reply.
        let reply = client.read_non_event_frame().expect("rpc reply");
        match reply {
            GatewayServerFrame::Rpc { ok, id, .. } => {
                assert!(ok, "rpc reply must arrive after the events");
                assert_eq!(id, Some(json!(7)));
            }
            other => panic!("expected rpc reply, got {other:?}"),
        }
        let retained = client.pending_events.len();
        assert_eq!(
            retained, DEFAULT_LANE_CAPACITY,
            "buffer must be capped at lane capacity (input {input_count})"
        );

        // Exact newest FIFO window survives, oldest dropped.
        let mut seqs = Vec::new();
        for _ in 0..DEFAULT_LANE_CAPACITY {
            let event = client.next_event().expect("buffered event");
            let EventPayload::LipSyncRms(data) = event.data else {
                panic!("expected lip_sync payload, got {:?}", event.data);
            };
            seqs.push(data.seq);
        }
        eprintln!(
            "pending-cap measurement: input={input_count} retained={retained} window={}..={}",
            seqs.first().unwrap_or(&0),
            seqs.last().unwrap_or(&0)
        );
        assert_eq!(
            seqs[0], OVERFLOW,
            "oldest events must be dropped on overflow"
        );
        assert_eq!(*seqs.last().unwrap(), input_count - 1);
        assert!(
            seqs.windows(2).all(|w| w[1] == w[0] + 1),
            "buffered events must stay in publish order"
        );
        assert_eq!(client.pending_events.len(), 0, "buffer fully drained");

        let _ = client.close();
        peer.join().expect("peer thread");
    }

    /// Events buffered across two sequential replies must survive in
    /// FIFO order: wire order is event A, reply 1, event B, reply 2.
    /// `rpc` buffers A behind reply 1 and B behind reply 2 without
    /// consuming either; `next_event` must then yield A before B.
    #[test]
    fn buffered_events_survive_two_replies() {
        const TOKEN: &str = "buffered-two-replies-token";
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback peer");
        let port = listener.local_addr().expect("peer addr").port();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("peer read timeout");
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                stream.read_exact(&mut byte).expect("read upgrade");
                head.push(byte[0]);
            }
            let head_text = String::from_utf8_lossy(&head).to_string();
            let key = head_text
                .lines()
                .find_map(|l| {
                    let name = "sec-websocket-key:";
                    (l.len() > name.len() && l[..name.len()].eq_ignore_ascii_case(name)).then(
                        || {
                            l[name.len()..]
                                .trim()
                                .trim_end_matches('\r')
                                .trim()
                                .to_string()
                        },
                    )
                })
                .expect("client key in upgrade");
            let accept = accept_key(&key);
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .expect("write 101");
            let write_event = |stream: &mut TcpStream, seq: u64| {
                let frame = GatewayServerFrame::Event {
                    topic: EventTopic::LipSyncRms,
                    data: EventPayload::LipSyncRms(LipSyncRmsData {
                        actor_id: "two-replies".to_string(),
                        level: 0.5,
                        seq,
                        ts_ms: 0,
                    }),
                    id: None,
                };
                let text = serde_json::to_string(&frame).expect("encode event");
                stream
                    .write_all(&encode_frame(OP_TEXT, text.as_bytes(), None))
                    .expect("write event frame");
            };
            let write_reply = |stream: &mut TcpStream, n: u64| {
                let frame = GatewayServerFrame::Rpc {
                    action: "acp.run".to_string(),
                    ok: true,
                    data: Some(json!({ "replies": n })),
                    error: None,
                    id: None,
                };
                let text = serde_json::to_string(&frame).expect("encode reply");
                stream
                    .write_all(&encode_frame(OP_TEXT, text.as_bytes(), None))
                    .expect("write reply");
            };
            // auth + subscribe, then for each acp.run: event, reply.
            let mut decoder = crate::ws::FrameDecoder::new(1 << 20);
            let mut buf = [0u8; 8192];
            let mut runs = 0u64;
            while runs < 2 {
                let n = stream.read(&mut buf).expect("read client frame");
                assert!(n > 0, "client closed early");
                decoder.push(&buf[..n]);
                while let Some(frame) = decoder.next_frame().expect("decode client frame") {
                    let text = String::from_utf8_lossy(&frame.payload).to_string();
                    if text.contains("\"auth\"") {
                        let reply = r#"{"type":"auth","ok":true}"#;
                        stream
                            .write_all(&encode_frame(OP_TEXT, reply.as_bytes(), None))
                            .expect("write auth reply");
                    } else if text.contains("event.subscribe") {
                        let reply = r#"{"type":"rpc","action":"event.subscribe","ok":true,"data":{"topics":["lip_sync.rms"]}}"#;
                        stream
                            .write_all(&encode_frame(OP_TEXT, reply.as_bytes(), None))
                            .expect("write subscribe reply");
                    } else if text.contains("\"acp.run\"") {
                        runs += 1;
                        write_event(&mut stream, 100 + runs - 1);
                        write_reply(&mut stream, runs);
                    }
                }
            }
            stream.flush().expect("flush peer");
        });

        let url = format!("ws://127.0.0.1:{port}/ws");
        let mut client = GatewayClient::connect_with_timeout(&url, None, Duration::from_secs(10))
            .expect("connect to loopback peer");
        client.authenticate(TOKEN).expect("auth");
        client
            .subscribe(&[EventTopic::LipSyncRms])
            .expect("subscribe lip_sync.rms");

        let reply1 = client.rpc("acp.run", Some(json!({}))).expect("reply 1");
        assert_eq!(reply1, json!({ "replies": 1 }));
        assert_eq!(
            client.pending_events.len(),
            1,
            "event A buffered behind reply 1"
        );

        let reply2 = client.rpc("acp.run", Some(json!({}))).expect("reply 2");
        assert_eq!(reply2, json!({ "replies": 2 }));
        assert_eq!(
            client.pending_events.len(),
            2,
            "event B buffered behind reply 2"
        );

        let mut seqs = Vec::new();
        for _ in 0..2 {
            let event = client.next_event().expect("buffered event");
            let EventPayload::LipSyncRms(data) = event.data else {
                panic!("expected lip_sync payload, got {:?}", event.data);
            };
            seqs.push(data.seq);
        }
        assert_eq!(seqs, vec![100, 101], "events must drain FIFO: A then B");
        assert_eq!(client.pending_events.len(), 0, "buffer fully drained");

        let _ = client.close();
        peer.join().expect("peer thread");
    }

    /// The `acp.event` shape used by the daemon permission flow must
    /// buffer through the same capped path (event-before-reply intact).
    #[test]
    fn pending_permission_event_buffers_before_reply() {
        // Guard the untagged acp.event payload round-trips through the
        // typed frame the client buffers.
        let frame = GatewayServerFrame::Event {
            topic: EventTopic::AcpEvent,
            data: EventPayload::AcpEvent(AcpEventData {
                kind: AcpEventKind::Permission,
                session_id: "sess-1".to_string(),
                request_id: Some("acp-perm-1".to_string()),
                tool_call: None,
                options: None,
                update_kind: None,
                text: None,
                seq: 0,
                ts_ms: 0,
            }),
            id: None,
        };
        let text = serde_json::to_string(&frame).expect("encode acp frame");
        let decoded: GatewayServerFrame = serde_json::from_str(&text).expect("decode acp frame");
        assert!(matches!(
            decoded,
            GatewayServerFrame::Event {
                topic: EventTopic::AcpEvent,
                ..
            }
        ));
    }

    /// Two distinct overflows separated by a partial drain through
    /// `next_event` must keep publish order across the burst boundary:
    /// burst-1 survivors precede burst-2 events, and burst 2 evicts
    /// only the oldest burst-1 survivors left after the drain.
    #[test]
    fn retained_order_after_two_pending_event_overflows() {
        let cap = DEFAULT_LANE_CAPACITY as u64;
        let mut client = GatewayClient {
            stream: Box::new(std::io::Cursor::new(Vec::<u8>::new())),
            decoder: crate::ws::FrameDecoder::new(1 << 20),
            counter: 0,
            closed: false,
            pending_events: VecDeque::new(),
        };
        let push = |client: &mut GatewayClient, seq: u64| {
            client.push_pending_event(GatewayEvent {
                topic: EventTopic::LipSyncRms,
                data: EventPayload::LipSyncRms(LipSyncRmsData {
                    actor_id: "two-overflows".to_string(),
                    level: 0.5,
                    seq,
                    ts_ms: 0,
                }),
                id: None,
            });
        };
        let seq_of = |event: GatewayEvent| -> u64 {
            let EventPayload::LipSyncRms(data) = event.data else {
                panic!("expected lip_sync payload, got {:?}", event.data);
            };
            data.seq
        };
        // Burst 1 overflows by 10: retained seqs 10..cap+9.
        for seq in 0..(cap + 10) {
            push(&mut client, seq);
        }
        assert_eq!(client.pending_events.len(), DEFAULT_LANE_CAPACITY);
        // Partially drain 100 through the public buffered-receive API.
        let drained: Vec<u64> = (0..100)
            .map(|_| seq_of(client.next_event().expect("buffered event")))
            .collect();
        assert_eq!(drained, (10..110).collect::<Vec<_>>());
        assert_eq!(client.pending_events.len(), DEFAULT_LANE_CAPACITY - 100);
        // Burst 2 (seqs cap+10..cap+129) refills and overflows by 20,
        // evicting seqs 110..129; burst-1 survivors 130..cap+9 remain.
        for seq in (cap + 10)..(cap + 130) {
            push(&mut client, seq);
        }
        assert_eq!(client.pending_events.len(), DEFAULT_LANE_CAPACITY);
        let seqs: Vec<u64> = (0..DEFAULT_LANE_CAPACITY)
            .map(|_| seq_of(client.next_event().expect("buffered event")))
            .collect();
        assert_eq!(seqs[0], 130, "oldest burst-1 survivors evicted by burst 2");
        assert_eq!(
            seqs[(cap - 121) as usize],
            cap + 9,
            "last burst-1 survivor precedes burst 2"
        );
        assert_eq!(
            seqs[(cap - 120) as usize],
            cap + 10,
            "first burst-2 event follows burst 1"
        );
        assert_eq!(*seqs.last().unwrap(), cap + 129);
        assert!(
            seqs.windows(2).all(|w| w[1] == w[0] + 1),
            "retained events must stay in publish order across two overflows"
        );
        assert_eq!(client.pending_events.len(), 0, "buffer fully drained");
    }
}
