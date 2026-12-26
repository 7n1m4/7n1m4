// SPDX-License-Identifier: MIT

//! Fetch the closed catalog's public artifacts into caller-owned staging files.

use super::{DownloadError, ModelInfo};
use bytes::Bytes;
use futures_util::{Stream, TryStreamExt};
use reqwest::header::{HeaderMap, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_RANGE};
use reqwest::{redirect, Client, StatusCode, Url};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::future::Future;
use std::io;
use std::pin::pin;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

const PROGRESS_STEP: usize = 256 * 1024;
const IDLE_LIMIT: Duration = Duration::from_secs(60);

// Hugging Face's .well-known/meta.json CDN and LFS hosts, plus the legacy Xet bridge.
// Do not follow arbitrary Hub paths, wildcard subdomains or shared cloud hosts.
fn allowed_redirect(url: &Url, hops: usize) -> bool {
    hops <= 4
        && url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && matches!(
            url.host_str(),
            Some(
                "us.aws.cdn.hf.co"
                    | "aws.cdn.hf.co"
                    | "us-east-1.aws.cdn.hf.co"
                    | "us-west-2.aws.cdn.hf.co"
                    | "eu-west-3.aws.cdn.hf.co"
                    | "ap-southeast-1.aws.cdn.hf.co"
                    | "us.gcp.cdn.hf.co"
                    | "us-east1.us.gcp.cdn.hf.co"
                    | "us-central1.us.gcp.cdn.hf.co"
                    | "us-west4.us.gcp.cdn.hf.co"
                    | "europe-west4.us.gcp.cdn.hf.co"
                    | "asia-southeast1.us.gcp.cdn.hf.co"
                    | "cdn-lfs.hf.co"
                    | "cdn-lfs-us-1.hf.co"
                    | "cdn-lfs-eu-1.hf.co"
                    | "transfer.xethub.hf.co"
                    | "transfer.xethub-eu.hf.co"
                    | "cas-bridge.xethub.hf.co"
            )
        )
}

async fn request(model: &ModelInfo) -> reqwest::Result<reqwest::Response> {
    Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .no_proxy()
        .referer(false)
        .redirect(redirect::Policy::custom(|attempt| {
            if allowed_redirect(attempt.url(), attempt.previous().len()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(4 * 60 * 60))
        .build()?
        .get(model.url)
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .await
}

// Never return or log a transport error: it may contain a temporary signed URL.
fn network_error(error: impl Error + 'static) -> DownloadError {
    let mut cause: &(dyn Error + 'static) = &error;
    loop {
        if cause
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::OutOfMemory)
        {
            return DownloadError::Memory;
        }
        let Some(source) = cause.source() else {
            return DownloadError::Network;
        };
        cause = source;
    }
}

async fn receive<T, E: Error + 'static>(
    cancel: &mut watch::Receiver<bool>,
    operation: impl Future<Output = Result<T, E>>,
) -> Result<T, DownloadError> {
    tokio::select! {
        biased;
        _ = cancel.wait_for(|&stopped| stopped) => Err(DownloadError::Cancelled),
        _ = tokio::time::sleep(IDLE_LIMIT) => Err(DownloadError::Network),
        result = operation => result.map_err(network_error),
    }
}

fn check_response(
    status: StatusCode,
    headers: &HeaderMap,
    length: Option<u64>,
    expected: u64,
) -> Result<(), DownloadError> {
    if status != StatusCode::OK {
        return Err(DownloadError::Network);
    }
    if headers.contains_key(CONTENT_RANGE)
        || headers
            .get_all(CONTENT_ENCODING)
            .iter()
            .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
        || length.is_some_and(|bytes| bytes != expected)
    {
        return Err(DownloadError::Integrity);
    }
    Ok(())
}

/// Compare the complete hash to the catalog's lowercase SHA-256, also on cache reopen.
pub(super) fn matches_digest(hash: Sha256, expected: &str) -> bool {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut actual = [0; 64];
    for (digits, &byte) in actual
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(hash.finalize().iter())
    {
        digits[0] = HEX[usize::from(byte >> 4)];
        digits[1] = HEX[usize::from(byte & 15)];
    }
    actual.as_slice() == expected.as_bytes()
}

/// The cache owns cancellation at publication, syncing, atomic rename and cleanup.
pub(super) async fn download(
    model: &ModelInfo,
    output: &mut File,
    cancel: &mut watch::Receiver<bool>,
    progress: impl FnMut(u64),
) -> Result<(), DownloadError> {
    let response = receive(cancel, request(model)).await?;
    check_response(
        response.status(),
        response.headers(),
        response.content_length(),
        model.bytes,
    )?;
    write_verified(
        response.bytes_stream(),
        model.bytes,
        model.sha256,
        output,
        cancel,
        progress,
    )
    .await
}

async fn write_verified<E: Error + 'static>(
    body: impl Stream<Item = Result<Bytes, E>>,
    expected: u64,
    sha256: &str,
    output: &mut File,
    cancel: &mut watch::Receiver<bool>,
    mut progress: impl FnMut(u64),
) -> Result<(), DownloadError> {
    let mut hash = Sha256::new();
    let mut written = 0_u64;
    let mut reported = 0;
    let result = async {
        let mut body = pin!(body);
        while let Some(chunk) = receive(cancel, body.try_next()).await? {
            if chunk.len() as u64 > expected - written {
                return Err(DownloadError::Integrity);
            }
            for part in chunk.chunks(PROGRESS_STEP) {
                if *cancel.borrow() || cancel.has_changed().is_err() {
                    return Err(DownloadError::Cancelled);
                }
                output.write_all(part).await?;
                hash.update(part);
                written += part.len() as u64;
                if written < expected && written - reported >= PROGRESS_STEP as u64 {
                    progress(written);
                    reported = written;
                }
            }
        }
        Ok(())
    }
    .await;
    // Tokio may still have a blocking write outstanding even after write_all
    // returns. Drain it on every exit before the owner unlinks or publishes.
    let flushed = output.flush().await;
    result?;
    flushed?;
    if *cancel.borrow() || cancel.has_changed().is_err() {
        return Err(DownloadError::Cancelled);
    }
    if written != expected || !matches_digest(hash, sha256) {
        return Err(DownloadError::Integrity);
    }
    progress(written);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, StreamExt};
    use std::io::{Read, Seek};
    use std::task::Poll;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn redirects_are_limited_to_https_download_hosts_without_credentials() {
        let cdn = Url::parse("https://us.aws.cdn.hf.co/object?signature=temporary").unwrap();
        assert!(allowed_redirect(&cdn, 1));
        assert!(!allowed_redirect(&cdn, 5));
        for location in [
            "http://us.aws.cdn.hf.co/object",
            "https://us.aws.cdn.hf.co:8443/object",
            "https://user:pass@us.aws.cdn.hf.co/object",
            "https://us.aws.cdn.hf.co.untrusted.invalid/object",
            "https://other.hf.co/object",
            "https://huggingface.co/other/repo/resolve/main/model",
            "https://127.0.0.1/object",
        ] {
            assert!(!allowed_redirect(&Url::parse(location).unwrap(), 1));
        }
    }

    #[test]
    fn redirects_partial_encoded_and_wrong_length_responses_never_reach_staging() {
        let mut headers = HeaderMap::new();
        for status in [StatusCode::FOUND, StatusCode::PARTIAL_CONTENT] {
            assert_eq!(
                check_response(status, &headers, Some(3), 3),
                Err(DownloadError::Network)
            );
        }
        assert_eq!(
            check_response(StatusCode::OK, &headers, Some(4), 3),
            Err(DownloadError::Integrity)
        );
        headers.insert(CONTENT_ENCODING, "gzip".parse().unwrap());
        assert_eq!(
            check_response(StatusCode::OK, &headers, None, 3),
            Err(DownloadError::Integrity)
        );
    }

    async fn stage(
        body: impl Stream<Item = io::Result<Bytes>>,
        expected: u64,
        cancel: &mut watch::Receiver<bool>,
    ) -> (Result<(), DownloadError>, Vec<u8>, Vec<u64>) {
        let mut output = File::from_std(tempfile::tempfile().unwrap());
        let mut progress = Vec::new();
        let result = write_verified(body, expected, ABC, &mut output, cancel, |n| {
            progress.push(n)
        })
        .await;
        let mut file = output.into_std().await;
        file.rewind().unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        (result, bytes, progress)
    }

    #[tokio::test]
    async fn only_complete_verified_bytes_get_final_progress() {
        let (_sender, mut cancel) = watch::channel(false);
        let body = stream::iter([Ok(Bytes::from_static(b"a")), Ok(Bytes::from_static(b"bc"))]);
        assert_eq!(
            stage(body, 3, &mut cancel).await,
            (Ok(()), b"abc".to_vec(), vec![3])
        );
        let rejected: [(&[u8], &[u8]); 3] = [(b"b", b"ab"), (b"bd", b"abd"), (b"bc!", b"a")];
        for (tail, bytes) in rejected {
            let body = stream::iter([Ok(Bytes::from_static(b"a")), Ok(Bytes::from_static(tail))]);
            let (result, written, progress) = stage(body, 3, &mut cancel).await;
            assert_eq!(result, Err(DownloadError::Integrity));
            assert_eq!(written, bytes);
            assert!(progress.is_empty());
        }
    }

    #[tokio::test]
    async fn interruption_after_exact_length_and_memory_errors_cannot_finish() {
        let (_sender, mut cancel) = watch::channel(false);
        for (kind, failure) in [
            (io::ErrorKind::ConnectionReset, DownloadError::Network),
            (io::ErrorKind::OutOfMemory, DownloadError::Memory),
        ] {
            let body = stream::iter([Ok(Bytes::from_static(b"abc")), Err(io::Error::from(kind))]);
            let (result, _, progress) = stage(body, 3, &mut cancel).await;
            assert_eq!(result, Err(failure));
            assert!(progress.is_empty());
        }
    }

    #[tokio::test]
    async fn failed_staging_write_or_flush_cannot_report_completion() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut read_only = File::open(file.path()).await.unwrap();
        let (_sender, mut cancel) = watch::channel(false);
        let body = stream::iter([Ok::<_, io::Error>(Bytes::from_static(b"abc"))]);
        let mut progress = Vec::new();
        let result = write_verified(body, 3, ABC, &mut read_only, &mut cancel, |n| {
            progress.push(n)
        })
        .await;
        assert_eq!(result, Err(DownloadError::Storage));
        assert!(progress.is_empty());
        assert_eq!(file.as_file().metadata().unwrap().len(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_request_times_out_but_cancellation_wakes_it_immediately() {
        let (sender, mut cancel) = watch::channel(false);
        let stalled = std::future::pending::<io::Result<()>>();
        assert_eq!(
            receive(&mut cancel, stalled).await,
            Err(DownloadError::Network)
        );
        let stalled = std::future::poll_fn(|_| {
            sender.send(true).unwrap();
            Poll::<io::Result<()>>::Pending
        });
        assert_eq!(
            receive(&mut cancel, stalled).await,
            Err(DownloadError::Cancelled)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_body_cancels_after_batched_progress_without_eof() {
        let (sender, mut cancel) = watch::channel(false);
        let prefix = Bytes::from(vec![7; PROGRESS_STEP]);
        let body = stream::iter([Ok(prefix.clone())]).chain(stream::poll_fn(|_| {
            sender.send(true).unwrap();
            Poll::Pending
        }));
        let (result, written, progress) = stage(body, PROGRESS_STEP as u64 + 1, &mut cancel).await;
        assert_eq!(result, Err(DownloadError::Cancelled));
        assert_eq!(written.as_slice(), prefix.as_ref());
        assert_eq!(progress, [PROGRESS_STEP as u64]);
    }
}
