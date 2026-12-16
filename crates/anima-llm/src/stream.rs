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

    #[test]
    fn payload_mapper_some_variant_is_passed_through_with_chunk_fields() {
        let mut map: Box<PayloadMapper> = Box::new(|data: &str| {
            Ok(data.strip_prefix("hello:").map(ChatChunk::text))
        });
        let chunk = map("hello:world")
            .expect("mapper must not error on a well-formed payload")
            .expect("mapper must yield a chunk for a hello payload");
        assert_eq!(chunk.delta, "world");
        assert_eq!(chunk.finish_reason, None);
        assert_eq!(chunk.reasoning, None);
        assert!(chunk.tool_calls.is_empty());
        assert_send(&map);
    }

    #[test]
    fn payload_mapper_none_variant_skips_the_frame() {
        let mut map: Box<PayloadMapper> = Box::new(|data: &str| {
            if data == "[PING]" {
                Ok(None)
            } else {
                Ok(Some(ChatChunk::text(data)))
            }
        });
        assert!(map("[PING]").unwrap().is_none());
        let chunk = map("token").unwrap().expect("non-ping payload yields a chunk");
        assert_eq!(chunk.delta, "token");
    }

    #[test]
    fn payload_mapper_error_variant_preserves_variant_and_message() {
        let mut map: Box<PayloadMapper> = Box::new(|data: &str| {
            Err(LlmError::Provider(format!("bad payload: {data}")))
        });
        let err = map("garbage").expect_err("mapper must surface the payload as an error");
        match err {
            LlmError::Provider(msg) => assert_eq!(msg, "bad payload: garbage"),
            other => panic!("expected Provider error, got {other:?}"),
        }
    }

    #[test]
    fn payload_mapper_is_stateful_across_sequential_frames() {
        let mut calls = 0usize;
        let mut map: Box<PayloadMapper> = Box::new(move |data: &str| {
            calls += 1;
            Ok(Some(ChatChunk::text(format!("{calls}:{data}"))))
        });
        assert_eq!(map("a").unwrap().unwrap().delta, "1:a");
        assert_eq!(map("b").unwrap().unwrap().delta, "2:b");
        assert_eq!(map("c").unwrap().unwrap().delta, "3:c");
    }
}
