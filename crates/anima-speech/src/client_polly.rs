// SPDX-License-Identifier: MIT

//! AWS Polly native speech endpoint (SigV4-signed).
//!
//! Port of the Vue registry entry (`aws-polly-tts`):
//! `POST https://polly.{region}.amazonaws.com/v1/speech`
//! body `{Engine, OutputFormat: 'mp3', Text, VoiceId}`, signed with `service=polly`.
//!
//! Credential mapping mirrors the Vue app: `config.api_key` is the **Access Key ID**;
//! the Secret Access Key and region come from `extra.secret_access_key` / `extra.region`.
//!
//! The signature is computed locally with HMAC-SHA256 (no AWS SDK). There is no AWS
//! SigV4 test vector inside this repo, so the implementation is structured to follow
//! the documented algorithm exactly (canonical request → string to sign → derived
//! signing key) and is covered by unit tests for determinism and shape; it has NOT
//! been verified against a live AWS Polly endpoint from this environment.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::client_common::{error_body, one_shot};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::encode_hex;

type HmacSha256 = Hmac<Sha256>;

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    // HMAC accepts keys of any length; unwrap is safe by construction.
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts arbitrary key lengths");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn sha256_hex(data: &[u8]) -> String {
    encode_hex(&Sha256::digest(data))
}

fn amz_now() -> (String, String) {
    // SigV4 wants x-amz-date = %Y%m%dT%H%M%SZ and date scope = %Y%m%d.
    // No chrono dependency: compute civil-from-days manually (Howard Hinnant's algorithm).
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;

    // Civil from days algorithm (valid for 1970..9999).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    let amz_date = format!(
        "{year:04}{mo:02}{da:02}T{hour:02}{min:02}{sec:02}Z",
        mo = m,
        da = d,
    );
    let date_stamp = format!("{year:04}{mo:02}{da:02}", mo = m, da = d);
    (amz_date, date_stamp)
}

fn uri_encode_path(path: &str) -> String {
    // RFC 3986: keep unreserved + '/'; encode everything else.
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Client for AWS Polly's `v1/speech` endpoint.
pub struct PollyClient {
    pub(crate) id: String,
    pub(crate) region: String,
    pub(crate) access_key_id: String,
    pub(crate) secret_access_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) http: reqwest::Client,
}

struct SignedRequest {
    url: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl PollyClient {
    fn sign(&self, body: &str, amz_date: &str, date_stamp: &str) -> SignedRequest {
        let host = format!("polly.{}.amazonaws.com", self.region);
        let path = "/v1/speech";
        let canonical_uri = uri_encode_path(path);
        let canonical_query = "";
        let payload_hash = sha256_hex(body.as_bytes());
        let content_type = "application/json";

        // SigV4 requires signed headers sorted by lowercase name: content-type, host,
        // x-amz-content-sha256, x-amz-date.
        let canonical_headers = format!(
            "content-type:{content_type}\nhost:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
        );
        let signed_headers = "content-type;host;x-amz-content-sha256;x-amz-date";

        let canonical_request = format!(
            "POST\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );

        let scope = format!("{date_stamp}/{}/polly/aws4_request", self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );

        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"polly");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = encode_hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.access_key_id
        );

        SignedRequest {
            url: format!("https://{host}{path}"),
            headers: vec![
                ("Content-Type".into(), content_type.to_string()),
                ("X-Amz-Date".into(), amz_date.to_string()),
                ("X-Amz-Content-Sha256".into(), payload_hash),
                ("Authorization".into(), authorization),
            ],
            body: body.to_string(),
        }
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for PollyClient {
    fn id(&self) -> &str {
        &self.id
    }

    async fn synthesize(
        &self,
        text: &str,
        voice: &str,
        options: &SynthesizeOptions,
    ) -> Result<AudioStream, SpeechError> {
        if text.trim().is_empty() {
            return Err(SpeechError::InvalidConfig(
                "cannot synthesize empty text".into(),
            ));
        }
        if self.access_key_id.trim().is_empty() {
            return Err(SpeechError::InvalidConfig(
                "aws-polly-tts requires config.api_key (the AWS Access Key ID)".into(),
            ));
        }
        let engine = options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model.clone());
        let voice_id = if voice.trim().is_empty() {
            if self.voice.trim().is_empty() {
                "Ivy"
            } else {
                self.voice.trim()
            }
        } else {
            voice.trim()
        };

        let body = serde_json::json!({
            "Engine": engine,
            "OutputFormat": "mp3",
            "Text": text,
            "VoiceId": voice_id,
        })
        .to_string();

        let (amz_date, date_stamp) = amz_now();
        let signed = self.sign(&body, &amz_date, &date_stamp);

        let client = &self.http;

        let mut request = client.post(&signed.url).body(signed.body);
        for (name, value) in &signed.headers {
            request = request.header(name.as_str(), value.as_str());
        }

        let resp = request.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for v1/speech: {body}",
                self.id,
                status.as_u16()
            )));
        }
        let bytes = resp.bytes().await.map_err(SpeechError::from)?;
        Ok(one_shot(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amz_now_uses_sigv4_formats() {
        let (amz, date) = amz_now();
        assert_eq!(amz.len(), 16);
        assert_eq!(date.len(), 8);
        assert!(amz.ends_with('Z'));
        assert!(amz.starts_with(&date));
    }

    #[test]
    fn sign_is_deterministic_and_well_formed() {
        let client = PollyClient {
            id: "aws-polly-tts".into(),
            region: "eu-central-1".into(),
            access_key_id: "AKIAEXAMPLE".into(),
            secret_access_key: "secret".into(),
            model: "neural".into(),
            voice: "Ivy".into(),
            http: reqwest::Client::new(),
        };
        let a = client.sign("{}", "20260101T000000Z", "20260101");
        let b = client.sign("{}", "20260101T000000Z", "20260101");
        assert_eq!(a.url, "https://polly.eu-central-1.amazonaws.com/v1/speech");
        let auth = |s: &SignedRequest| {
            s.headers
                .iter()
                .find(|(n, _)| n == "Authorization")
                .map(|(_, v)| v.clone())
                .expect("authorization header present")
        };
        assert_eq!(auth(&a), auth(&b));
        let authorization = auth(&a);
        assert!(authorization.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20260101/eu-central-1/polly/aws4_request"
        ));
        assert!(authorization
            .contains("SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date"));
        assert!(authorization.contains("Signature="));
        let signature = authorization.rsplit("Signature=").next().unwrap();
        assert_eq!(signature.len(), 64);
        assert!(signature.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn sign_depends_on_secret() {
        let mut client = PollyClient {
            id: "aws-polly-tts".into(),
            region: "us-east-1".into(),
            access_key_id: "AKIA".into(),
            secret_access_key: "secret-a".into(),
            model: "neural".into(),
            voice: "Ivy".into(),
            http: reqwest::Client::new(),
        };
        let a = client.sign("{}", "20260101T000000Z", "20260101");
        client.secret_access_key = "secret-b".into();
        let b = client.sign("{}", "20260101T000000Z", "20260101");
        let auth = |s: &SignedRequest| {
            s.headers
                .iter()
                .find(|(n, _)| n == "Authorization")
                .map(|(_, v)| v.clone())
        };
        assert_ne!(auth(&a), auth(&b));
    }

    #[test]
    fn path_encoding_keeps_slashes() {
        assert_eq!(uri_encode_path("/v1/speech"), "/v1/speech");
        assert_eq!(uri_encode_path("/v1/weird path"), "/v1/weird%20path");
    }

    #[test]
    fn path_encoding_encodes_space_beside_non_ascii() {
        assert_eq!(uri_encode_path("/v1/café speech"), "/v1/caf%C3%A9%20speech");
    }
}

#[cfg(test)]
mod tdd_w018_tests {
    use super::*;
    use crate::error::SpeechError;
    use crate::types::SynthesizeOptions;

    fn client(id: &str, region: &str, key: &str, secret: &str, model: &str, voice: &str) -> PollyClient {
        PollyClient {
            id: id.into(),
            region: region.into(),
            access_key_id: key.into(),
            secret_access_key: secret.into(),
            model: model.into(),
            voice: voice.into(),
            http: reqwest::Client::new(),
        }
    }
    fn default_client() -> PollyClient {
        client("aws-polly-tts", "us-east-1", "AKIAEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "neural", "Ivy")
    }
    fn header<'a>(req: &'a SignedRequest, name: &str) -> &'a str {
        req.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str()).expect("header present")
    }

    #[test]
    fn id_returns_configured_and_empty() {
        assert_eq!(default_client().id(), "aws-polly-tts");
        assert_eq!(client("", "r", "k", "s", "m", "v").id(), "");
    }

    #[tokio::test]
    async fn empty_and_whitespace_text_rejected_before_any_request() {
        let c = default_client();
        for text in ["", "   ", "\t\n"] {
            match c.synthesize(text, "Ivy", &SynthesizeOptions::default()).await {
                Err(SpeechError::InvalidConfig(msg)) => assert!(msg.contains("empty text"), "{msg}"),
                Err(other) => panic!("expected InvalidConfig, got {other:?}"),
                Ok(_) => panic!("expected InvalidConfig, got Ok(stream)"),
            }
        }
    }

    #[tokio::test]
    async fn missing_or_blank_access_key_rejected() {
        for key in ["", "   "] {
            let c = client("p", "us-east-1", key, "secret", "neural", "Ivy");
            match c.synthesize("hello", "Ivy", &SynthesizeOptions::default()).await {
                Err(SpeechError::InvalidConfig(msg)) => assert!(msg.contains("Access Key ID"), "{msg}"),
                Err(other) => panic!("expected InvalidConfig, got {other:?}"),
                Ok(_) => panic!("expected InvalidConfig, got Ok(stream)"),
            }
        }
    }

    #[tokio::test]
    async fn empty_text_takes_precedence_over_missing_key() {
        let c = client("p", "us-east-1", "", "secret", "neural", "Ivy");
        match c.synthesize("  ", "Ivy", &SynthesizeOptions::default()).await {
            Err(SpeechError::InvalidConfig(msg)) => assert!(msg.contains("empty text")),
            Err(other) => panic!("expected InvalidConfig, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig, got Ok(stream)"),
        }
    }

    #[test]
    fn sign_url_headers_and_body_preserved() {
        let c = default_client();
        let s = c.sign("{\"Text\":\"hi\"}", "20260101T120000Z", "20260101");
        assert_eq!(s.url, "https://polly.us-east-1.amazonaws.com/v1/speech");
        assert_eq!(s.body, "{\"Text\":\"hi\"}");
        assert_eq!(header(&s, "Content-Type"), "application/json");
        assert_eq!(header(&s, "X-Amz-Date"), "20260101T120000Z");
        // payload hash is SHA-256 of body, matches sha256_hex helper
        assert_eq!(header(&s, "X-Amz-Content-Sha256"), sha256_hex(b"{\"Text\":\"hi\"}"));
        assert_eq!(s.headers.len(), 4);
    }

    #[test]
    fn sign_url_reflects_region_verbatim() {
        let s = client("p", "eu-west-2", "AK", "sk", "m", "v").sign("{}", "20260101T000000Z", "20260101");
        assert_eq!(s.url, "https://polly.eu-west-2.amazonaws.com/v1/speech");
        assert!(header(&s, "Authorization").contains("/20260101/eu-west-2/polly/aws4_request"));
    }

    #[test]
    fn sign_matches_independent_sigv4_recomputation() {
        // Recompute expected signature from documented algorithm.
        let c = default_client();
        let body = "{\"Engine\":\"neural\"}";
        let s = c.sign(body, "20260101T000000Z", "20260101");
        let payload_hash = sha256_hex(body.as_bytes());
        let canonical = format!("POST\n/v1/speech\n\ncontent-type:application/json\nhost:polly.us-east-1.amazonaws.com\nx-amz-content-sha256:{payload_hash}\nx-amz-date:20260101T000000Z\n\ncontent-type;host;x-amz-content-sha256;x-amz-date\n{payload_hash}");
        let sts = format!("AWS4-HMAC-SHA256\n20260101T000000Z\n20260101/us-east-1/polly/aws4_request\n{}", sha256_hex(canonical.as_bytes()));
        let k_date = hmac_sha256(b"AWS4wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", b"20260101");
        let k_region = hmac_sha256(&k_date, b"us-east-1");
        let k_service = hmac_sha256(&k_region, b"polly");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let expected = encode_hex(&hmac_sha256(&k_signing, sts.as_bytes()));
        let auth = header(&s, "Authorization");
        assert!(auth.ends_with(&format!("Signature={expected}")), "{auth} vs {expected}");
    }

    #[test]
    fn sign_sensitive_to_body_date_access_key_and_region() {
        let base = default_client();
        let sig = |c: &PollyClient, body: &str, date: &str, stamp: &str| header(&c.sign(body, date, stamp), "Authorization").rsplit("Signature=").next().unwrap().to_string();
        let a = sig(&base, "{}", "20260101T000000Z", "20260101");
        assert_ne!(a, sig(&base, "{ }", "20260101T000000Z", "20260101"));
        assert_ne!(a, sig(&base, "{}", "20260102T000000Z", "20260102"));
        // Access key id appears only in Credential= prefix, not in signature itself.
        assert_eq!(a, sig(&client("aws-polly-tts", "us-east-1", "OTHER", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "neural", "Ivy"), "{}", "20260101T000000Z", "20260101"));
        assert_ne!(a, sig(&client("aws-polly-tts", "ap-south-1", "AKIAEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "neural", "Ivy"), "{}", "20260101T000000Z", "20260101"));
    }

    #[test]
    fn sha256_hex_known_vectors() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn hmac_sha256_known_vector() {
        // RFC 4231 test case 1 (key = 20 x 0x0b)
        assert_eq!(encode_hex(&hmac_sha256(&[0x0bu8; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        // empty key/data distinct from non-empty
        assert_ne!(hmac_sha256(b"", b""), hmac_sha256(b"k", b""));
    }

    #[test]
    fn uri_encode_path_rules() {
        assert_eq!(uri_encode_path(""), "");
        assert_eq!(uri_encode_path("/v1/speech"), "/v1/speech");
        assert_eq!(uri_encode_path("AZaz09-._~"), "AZaz09-._~");
        assert_eq!(uri_encode_path("?&=+#"), "%3F%26%3D%2B%23");
        assert_eq!(uri_encode_path("a b\tc"), "a%20b%09c");
        assert_eq!(uri_encode_path("%"), "%25");
    }

    #[test]
    fn amz_now_shape_and_consistency() {
        let (amz, stamp) = amz_now();
        assert_eq!(amz.len(), 16);
        assert!(amz.starts_with(&stamp));
        assert!(amz.ends_with('Z'));
        assert_eq!(&amz[8..9], "T");
        assert!(stamp.chars().all(|ch| ch.is_ascii_digit()));
        // date fields plausible (all-digit check + separators)
        assert!(amz[..8].chars().all(|ch| ch.is_ascii_digit()));
        assert!(amz[9..15].chars().all(|ch| ch.is_ascii_digit()));
    }

    #[test]
    fn sign_empty_secret_still_produces_wellformed_auth() {
        // Documents current behaviour: empty secret is NOT validated (goes to network).
        let s = client("p", "us-east-1", "AK", "", "m", "v").sign("{}", "20260101T000000Z", "20260101");
        let auth = header(&s, "Authorization");
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AK/"));
        assert_eq!(auth.rsplit("Signature=").next().unwrap().len(), 64);
    }
}
