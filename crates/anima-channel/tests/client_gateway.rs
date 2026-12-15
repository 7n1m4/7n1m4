// SPDX-License-Identifier: MIT

//! Integration test for the blocking gateway client. Spins the real server
//! on an ephemeral port and checks the Rust client can authenticate, call
//! read-only RPCs, and fail authentication cleanly.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use anima_channel::wire::{
    CoreStatusReply, EventPayload, EventTopic, GatewayEvent, GatewayServerFrame, LipSyncRmsData,
};
use anima_channel::{get_or_create_certs, tls_server_config};
use anima_channel::{
    ChannelConfig, ChannelServer, GatewayClient, GatewayClientError, RendererHandlers,
};

const TOKEN: &str = "client-gateway-test-token";

fn start_server() -> anima_channel::ServerHandle {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    ChannelServer::bind("127.0.0.1", 0, &config)
        .expect("bind channel server")
        .spawn()
        .expect("spawn channel server")
}

#[test]
fn plain_ws_client_round_trip() {
    let handle = start_server();
    let port = handle.port();
    let mut client = GatewayClient::connect(&format!("ws://127.0.0.1:{port}/ws"), None)
        .expect("connect to channel server");

    client.authenticate(TOKEN).expect("authenticate");
    let ping = client.runtime_ping().expect("runtime.ping");
    assert!(ping.pong);
    assert!(ping.time > 0);
    let status = client.runtime_status().expect("runtime.status");
    assert_eq!(status.protocol, "airi-channel/1");
    assert_eq!(status.app, "airi-slint");
    assert!(status.uptime_seconds < 3600);

    client.close().expect("close gateway");
    handle.stop();
}

#[test]
fn bad_token_is_rejected_as_authentication_error() {
    let handle = start_server();
    let port = handle.port();
    let mut client = GatewayClient::connect(&format!("ws://127.0.0.1:{port}/ws"), None)
        .expect("connect to channel server");

    let err = client
        .authenticate("definitely-not-the-token")
        .expect_err("bad token must fail");
    assert!(
        matches!(err, GatewayClientError::Authentication { ref code, .. } if code == "invalid_token"),
        "expected invalid_token authentication error, got {err:?}"
    );

    handle.stop();
}

#[test]
fn wss_client_round_trip_with_generated_ca() {
    anima_channel::install_default_crypto_provider();
    let dir = tempfile::tempdir().expect("cert dir");
    let bundle = get_or_create_certs(
        dir.path(),
        &anima_channel::san_domains(&["localhost".to_string()]),
    )
    .expect("mint certs");
    let tls =
        Arc::new(tls_server_config(&bundle.cert_pem, &bundle.key_pem).expect("server config"));
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let server =
        ChannelServer::bind_tls("127.0.0.1", 0, &config, tls).expect("bind TLS channel server");
    let server = server.spawn().expect("spawn TLS channel server");
    let port = server.port();

    let mut client = GatewayClient::connect(
        &format!("wss://localhost:{port}/ws"),
        Some(bundle.ca_cert_pem.as_bytes()),
    )
    .expect("connect over wss");
    client.authenticate(TOKEN).expect("authenticate over wss");
    let ping = client.runtime_ping().expect("runtime.ping over wss");
    assert!(ping.pong);

    client.close().expect("close TLS gateway");
    server.stop();
}

fn start_core_status_server() -> (anima_channel::ServerHandle, CoreStatusReply) {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let reply = CoreStatusReply {
        app: "airi-daemon".to_string(),
        version: "0.1.0".to_string(),
        core_available: true,
        store_available: true,
        store_health: "ok".to_string(),
        protocol: "airi-channel/1".to_string(),
        session_count: 3,
        message_count: 7,
    };
    let reply_clone = reply.clone();
    let mut handlers = RendererHandlers::new();
    handlers.insert(
        "core.status".to_string(),
        Box::new(move |_method: &str, _payload: &serde_json::Value| {
            Ok(serde_json::to_value(reply_clone.clone()).unwrap())
        }),
    );
    let server = ChannelServer::bind_with_renderer("127.0.0.1", 0, &config, handlers)
        .expect("bind channel server");
    (server.spawn().expect("spawn channel server"), reply)
}

#[test]
fn core_status_client_happy_path() {
    let (handle, expected) = start_core_status_server();
    let port = handle.port();
    let mut client = GatewayClient::connect(&format!("ws://127.0.0.1:{port}/ws"), None)
        .expect("connect to channel server");
    client.authenticate(TOKEN).expect("authenticate");
    let got = client.core_status().expect("core.status");
    assert_eq!(got, expected);
    client.close().expect("close gateway");
    handle.stop();
}

fn rms_event(actor: &str, level: f32) -> GatewayEvent {
    GatewayEvent::new(
        EventTopic::LipSyncRms,
        EventPayload::LipSyncRms(LipSyncRmsData {
            actor_id: actor.to_string(),
            level,
            seq: 0,
            ts_ms: 0,
        }),
    )
}

#[test]
fn server_pushes_event_without_a_preceding_client_frame() {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let server = ChannelServer::bind("127.0.0.1", 0, &config).expect("bind channel server");
    let bus = server.event_bus();
    let handle = server.spawn().expect("spawn channel server");
    let port = handle.port();
    let mut client = GatewayClient::connect(&format!("ws://127.0.0.1:{port}/ws"), None)
        .expect("connect to channel server");
    client.authenticate(TOKEN).expect("authenticate");

    let reply = client
        .subscribe(&[EventTopic::LipSyncRms])
        .expect("subscribe");
    assert_eq!(reply.topics, vec![EventTopic::LipSyncRms]);

    // From here the client sends NOTHING. The server must still push the
    // published event on its own read-loop poll.
    bus.publish(rms_event("actor-1", 0.75));
    let event = client.next_event().expect("server-initiated event");
    assert_eq!(event.topic, EventTopic::LipSyncRms);
    let EventPayload::LipSyncRms(data) = event.data else {
        panic!("expected a lip_sync.rms payload");
    };
    assert_eq!(data.actor_id, "actor-1");
    assert_eq!(data.level, 0.75);
    assert!(data.seq < 10, "bus assigns a monotonic sequence");
    assert!(data.ts_ms > 0, "bus stamps a source timestamp");

    // Unsubscribing stops delivery: a later publish must not arrive.
    client
        .unsubscribe(&[EventTopic::LipSyncRms])
        .expect("unsubscribe");
    bus.publish(rms_event("actor-1", 0.5));
    let mut quiet = GatewayClient::connect_with_timeout(
        &format!("ws://127.0.0.1:{port}/ws"),
        None,
        Duration::from_millis(250),
    )
    .expect("connect quiet client");
    quiet
        .authenticate(TOKEN)
        .expect("authenticate quiet client");
    bus.publish(rms_event("quiet", 0.9)); // quiet client never subscribed
    assert!(
        quiet.next_event().is_err(),
        "unsubscribed session must receive no events"
    );

    client.close().expect("close gateway");
    handle.stop();
}

#[test]
fn event_before_reply_remains_available() {
    // Deterministic loopback peer: writes event A, then reply 1. The
    // client's RPC must resolve from reply 1 and buffered A must be
    // consumed exactly once via next_event.
    fn sha1(input: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
        let bitlen = (input.len() as u64).wrapping_mul(8);
        let mut msg = input.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bitlen.to_be_bytes());
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[i * 4],
                    chunk[i * 4 + 1],
                    chunk[i * 4 + 2],
                    chunk[i * 4 + 3],
                ]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for i in 0..80 {
                let (f, k) = match i {
                    0..=19 => ((b & c) | (!b & d), 0x5a827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                    _ => (b ^ c ^ d, 0xca62c1d6),
                };
                let tmp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(w[i]);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = tmp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
    fn b64(data: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = c.len();
            let v = ((c[0] as u32) << 16)
                | ((*c.get(1).unwrap_or(&0) as u32) << 8)
                | (*c.get(2).unwrap_or(&0) as u32);
            s.push(T[(v >> 18) as usize & 63] as char);
            s.push(T[(v >> 12) as usize & 63] as char);
            s.push(if n > 1 {
                T[(v >> 6) as usize & 63] as char
            } else {
                '='
            });
            s.push(if n > 2 {
                T[v as usize & 63] as char
            } else {
                '='
            });
        }
        s
    }
    fn server_text(payload: &[u8]) -> Vec<u8> {
        let mut f = vec![0x81u8];
        if payload.len() < 126 {
            f.push(payload.len() as u8);
        } else if payload.len() <= 0xffff {
            f.push(126);
            f.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            f.push(127);
            f.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        f.extend_from_slice(payload);
        f
    }
    fn read_client_text(stream: &mut std::net::TcpStream) -> String {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).expect("peer frame header");
        let masked = h[1] & 0x80 != 0;
        let mut len = (h[1] & 0x7f) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).expect("peer len16");
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).expect("peer len64");
            len = u64::from_be_bytes(b);
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            stream.read_exact(&mut m).expect("peer mask");
            m
        } else {
            [0u8; 4]
        };
        let mut payload = vec![0u8; len as usize];
        stream.read_exact(&mut payload).expect("peer payload");
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        String::from_utf8_lossy(&payload).to_string()
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback peer");
    let port = listener.local_addr().expect("peer addr").port();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("peer accept");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("peer timeout");
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            stream.read_exact(&mut byte).expect("peer upgrade read");
            head.push(byte[0]);
        }
        let head_text = String::from_utf8_lossy(&head).to_string();
        let key = head_text
            .lines()
            .find_map(|l| {
                let name = "sec-websocket-key:";
                (l.len() > name.len() && l[..name.len()].eq_ignore_ascii_case(name)).then(|| {
                    l[name.len()..]
                        .trim()
                        .trim_end_matches('\r')
                        .trim()
                        .to_string()
                })
            })
            .expect("client websocket key");
        let digest = sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
        stream
            .write_all(
                format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    b64(&digest)
                )
                .as_bytes(),
            )
            .expect("peer 101");
        // auth -> ok, subscribe -> ok, ping -> event A then reply 1.
        loop {
            let text = read_client_text(&mut stream);
            if text.contains("event.subscribe") {
                let frame = GatewayServerFrame::Rpc {
                    action: "event.subscribe".to_string(),
                    ok: true,
                    data: Some(serde_json::json!({"topics":["lip_sync.rms"]})),
                    error: None,
                    id: None,
                };
                let s = serde_json::to_string(&frame).expect("encode subscribe reply");
                stream
                    .write_all(&server_text(s.as_bytes()))
                    .expect("write subscribe reply");
            } else if text.contains("runtime.ping") {
                let ev = GatewayServerFrame::Event {
                    topic: EventTopic::LipSyncRms,
                    data: EventPayload::LipSyncRms(LipSyncRmsData {
                        actor_id: "event-a".to_string(),
                        level: 0.42,
                        seq: 4242,
                        ts_ms: 7,
                    }),
                    id: None,
                };
                let s = serde_json::to_string(&ev).expect("encode event A");
                stream
                    .write_all(&server_text(s.as_bytes()))
                    .expect("write event A");
                let reply = GatewayServerFrame::Rpc {
                    action: "runtime.ping".to_string(),
                    ok: true,
                    data: Some(serde_json::json!({"pong":true,"time":10,"uptimeSeconds":2})),
                    error: None,
                    id: None,
                };
                let s = serde_json::to_string(&reply).expect("encode reply 1");
                stream
                    .write_all(&server_text(s.as_bytes()))
                    .expect("write reply 1");
                stream.flush().expect("flush peer");
                break;
            } else if text.contains("auth") {
                stream
                    .write_all(&server_text(br#"{"type":"auth","ok":true}"#))
                    .expect("write auth reply");
            }
        }
        // Keep the socket open until the client drains/closes.
        let _ = stream.read(&mut [0u8; 64]);
    });

    let mut client = GatewayClient::connect_with_timeout(
        &format!("ws://127.0.0.1:{port}/ws"),
        None,
        Duration::from_millis(500),
    )
    .expect("connect to loopback peer");
    client.authenticate(TOKEN).expect("authenticate");
    client
        .subscribe(&[EventTopic::LipSyncRms])
        .expect("subscribe");

    // Request resolves from reply 1 despite event A arriving first.
    let ping = client
        .runtime_ping()
        .expect("runtime.ping resolves after event A");
    assert!(ping.pong);
    assert_eq!((ping.time, ping.uptime_seconds), (10, 2));

    // Buffered A is returned exactly once, intact.
    let event = client.next_event().expect("buffered event A");
    assert_eq!(event.topic, EventTopic::LipSyncRms);
    let EventPayload::LipSyncRms(data) = event.data else {
        panic!("expected lip_sync.rms payload A");
    };
    assert_eq!(data.actor_id, "event-a");
    assert_eq!(data.level, 0.42);
    assert_eq!(data.seq, 4242);

    // No second copy remains buffered/on the wire.
    assert!(
        client.next_event().is_err(),
        "event A must be consumed exactly once"
    );
    let _ = client.close();
    peer.join().expect("peer thread");
}

#[test]
fn subscribe_with_bad_topic_is_a_rpc_error() {
    let handle = start_server();
    let port = handle.port();
    let mut client = GatewayClient::connect(&format!("ws://127.0.0.1:{port}/ws"), None)
        .expect("connect to channel server");
    client.authenticate(TOKEN).expect("authenticate");

    let err = client
        .rpc(
            "event.subscribe",
            Some(serde_json::json!({"topics": ["not.a.topic"]})),
        )
        .expect_err("unknown topic must fail");
    assert!(
        matches!(err, GatewayClientError::Rpc { ref code, .. } if code == "rpc_bad_topic"),
        "expected rpc_bad_topic, got {err:?}"
    );
    handle.stop();
}

#[test]
fn core_status_client_error_path() {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let mut handlers = RendererHandlers::new();
    handlers.insert(
        "core.status".to_string(),
        Box::new(|_method: &str, _payload: &serde_json::Value| {
            Err("core unavailable: boom".to_string())
        }),
    );
    let server = ChannelServer::bind_with_renderer("127.0.0.1", 0, &config, handlers)
        .expect("bind channel server");
    let handle = server.spawn().expect("spawn channel server");
    let port = handle.port();
    let mut client = GatewayClient::connect(&format!("ws://127.0.0.1:{port}/ws"), None)
        .expect("connect to channel server");
    client.authenticate(TOKEN).expect("authenticate");
    let err = client.core_status().expect_err("core.status must fail");
    assert!(
        matches!(err, GatewayClientError::Rpc { ref action, .. } if action == "core.status"),
        "expected Rpc error, got {err:?}"
    );
    handle.stop();
}
