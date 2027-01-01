// SPDX-License-Identifier: MIT

//! Shared byte-stream → [`ChatStream`] pump.

use futures_util::StreamExt as _;

use crate::sse::{SseItem, SseParser};
use crate::types::ChatChunk;
use crate::{ChatStream, LlmError};

/// Map one SSE `data:` payload to an optional chunk.
///
/// `Ok(None)` skips the frame (pings, content-block starts, ...).
/// `Err(..)` is yielded as a single stream item and terminates the stream.
pub(crate) type PayloadMapper = dyn FnMut(&str) -> Result<Option<ChatChunk>, LlmError> + Send;

/// Consume a streaming (`text/event-stream`) response body into a [`ChatStream`].
pub(crate) fn sse_chat_stream(resp: reqwest::Response, mut map: Box<PayloadMapper>) -> ChatStream {
    Box::pin(async_stream::stream! {
        let mut parser = SseParser::new();
        let mut body = resp.bytes_stream();
        while let Some(chunk) = body.next().await {
            match chunk {
                Ok(bytes) => {
                    for item in parser.feed(&bytes) {
                        match item {
                            SseItem::Done => return,
                            SseItem::Frame(frame) => match map(&frame.data) {
                                Ok(Some(c)) => yield Ok(c),
                                Ok(None) => {}
                                Err(e) => {
                                    yield Err(e);
                                    return;
                                }
                            },
                        }
                    }
                }
                Err(e) => {
                    yield Err(LlmError::Transport(e));
                    return;
                }
            }
        }
        // Flush a trailing unterminated line, if any.
        for item in parser.finish() {
            if let SseItem::Frame(frame) = item {
                match map(&frame.data) {
                    Ok(Some(c)) => yield Ok(c),
                    Ok(None) => {}
                    Err(e) => yield Err(e),
                }
            }
        }
    })
}

#[cfg(test)]
mod tdd_w026_tests {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}

    #[tokio::test]
    async fn payload_mapper_some_variant_is_passed_through_with_chunk_fields() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind finite SSE fixture");
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let serve = async move {
            let (mut socket, _) = listener.accept().await.expect("accept SSE request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).await.expect("read SSE request");
                assert_ne!(count, 0, "request ended before headers");
                request.extend_from_slice(&buffer[..count]);
                assert!(
                    request.len() <= 8192,
                    "fixture request exceeds header bound"
                );
            }
            let body = "data: hello:world\n\ndata: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write finite SSE response");
            socket.shutdown().await.expect("close SSE fixture");
        };
        let consume = async {
            let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("local HTTP client")
                .get(url)
                .send()
                .await
                .expect("receive real SSE response")
                .error_for_status()
                .expect("successful SSE response");
            let map: Box<PayloadMapper> =
                Box::new(|data: &str| Ok(data.strip_prefix("hello:").map(ChatChunk::text)));
            assert_send(&map);
            let mut stream = sse_chat_stream(response, map);
            let chunk = stream
                .next()
                .await
                .expect("pump must yield a chunk for the hello frame")
                .expect("pump must not error on a well-formed payload");
            assert!(
                stream.next().await.is_none(),
                "pump emits exactly one chunk"
            );
            chunk
        };
        let ((), chunk) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(serve, consume)
        })
        .await
        .expect("finite SSE fixture and pump terminate within deadline");
        assert_eq!(chunk.delta, "world");
        assert_eq!(chunk.finish_reason, None);
        assert_eq!(chunk.reasoning, None);
        assert!(chunk.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn payload_mapper_none_variant_skips_the_frame() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind finite SSE fixture");
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let serve = async move {
            let (mut socket, _) = listener.accept().await.expect("accept SSE request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).await.expect("read SSE request");
                assert_ne!(count, 0, "request ended before headers");
                request.extend_from_slice(&buffer[..count]);
                assert!(
                    request.len() <= 8192,
                    "fixture request exceeds header bound"
                );
            }
            let body = "data: [PING]\n\ndata: token\n\ndata: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write finite SSE response");
            socket.shutdown().await.expect("close SSE fixture");
        };
        let mut map: Box<PayloadMapper> = Box::new(|data: &str| {
            if data == "[PING]" {
                Ok(None)
            } else {
                Ok(Some(ChatChunk::text(data)))
            }
        });
        assert!(map("[PING]").unwrap().is_none());
        let consume = async {
            let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("local HTTP client")
                .get(url)
                .send()
                .await
                .expect("receive real SSE response")
                .error_for_status()
                .expect("successful SSE response");
            let mut stream = sse_chat_stream(response, map);
            let chunk = stream
                .next()
                .await
                .expect("non-ping frame yields a chunk")
                .expect("valid SSE frames must not error");
            assert_eq!(chunk.delta, "token");
            assert!(
                stream.next().await.is_none(),
                "PING produces no extra output"
            );
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(serve, consume)
        })
        .await
        .expect("finite SSE fixture and pump terminate within deadline");
    }

    #[tokio::test]
    async fn payload_mapper_error_variant_preserves_variant_and_message() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind finite SSE fixture");
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let serve = async move {
            let (mut socket, _) = listener.accept().await.expect("accept SSE request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).await.expect("read SSE request");
                assert_ne!(count, 0, "request ended before headers");
                request.extend_from_slice(&buffer[..count]);
                assert!(
                    request.len() <= 8192,
                    "fixture request exceeds header bound"
                );
            }
            let body = "data: garbage\n\ndata: subsequent\n\ndata: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write finite SSE response");
            socket.shutdown().await.expect("close SSE fixture");
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let mapper_calls = Arc::clone(&calls);
        let map: Box<PayloadMapper> = Box::new(move |data: &str| {
            mapper_calls.fetch_add(1, Ordering::Relaxed);
            Err(LlmError::Provider(format!("bad payload: {data}")))
        });
        let consume = async {
            let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("local HTTP client")
                .get(url)
                .send()
                .await
                .expect("receive real SSE response")
                .error_for_status()
                .expect("successful SSE response");
            let mut stream = sse_chat_stream(response, map);
            let err = stream
                .next()
                .await
                .expect("mapper error must be emitted")
                .expect_err("mapper must surface the payload as an error");
            match err {
                LlmError::Provider(msg) => assert_eq!(msg, "bad payload: garbage"),
                other => panic!("expected Provider error, got {other:?}"),
            }
            assert!(
                stream.next().await.is_none(),
                "pump terminates after mapper error"
            );
            assert_eq!(
                calls.load(Ordering::Relaxed),
                1,
                "subsequent frame must not reach mapper"
            );
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(serve, consume)
        })
        .await
        .expect("finite SSE fixture and pump terminate within deadline");
    }

    #[tokio::test]
    async fn payload_mapper_is_stateful_across_sequential_frames() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind finite SSE fixture");
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let serve = async move {
            let (mut socket, _) = listener.accept().await.expect("accept SSE request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).await.expect("read SSE request");
                assert_ne!(count, 0, "request ended before headers");
                request.extend_from_slice(&buffer[..count]);
                assert!(
                    request.len() <= 8192,
                    "fixture request exceeds header bound"
                );
            }
            let body = "data: a\n\ndata: b\n\ndata: c\n\ndata: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write finite SSE response");
            socket.shutdown().await.expect("close SSE fixture");
        };
        let mut calls = 0usize;
        let map: Box<PayloadMapper> = Box::new(move |data: &str| {
            calls += 1;
            Ok(Some(ChatChunk::text(format!("{calls}:{data}"))))
        });
        let consume = async {
            let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("local HTTP client")
                .get(url)
                .send()
                .await
                .expect("receive real SSE response")
                .error_for_status()
                .expect("successful SSE response");
            let mut stream = sse_chat_stream(response, map);
            for expected in ["1:a", "2:b", "3:c"] {
                let chunk = stream
                    .next()
                    .await
                    .expect("each sequential frame must yield a chunk")
                    .expect("stateful mapper must not error");
                assert_eq!(chunk.delta, expected);
            }
            assert!(
                stream.next().await.is_none(),
                "pump emits exactly three statefully mapped chunks then terminates"
            );
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(serve, consume)
        })
        .await
        .expect("finite SSE fixture and pump terminate within deadline");
    }
}
