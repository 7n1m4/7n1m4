// SPDX-License-Identifier: MIT

//! Local CA + server certificate management for the gateway (mkcert-style,
//! self-contained).
//!
//! The Electron gateway mints a private CA once (`websocket-ca-cert.pem` /
//! `websocket-ca-key.pem`), then issues short-lived server certificates whose
//! SANs cover `localhost`, loopback IPs, the configured hostname, and the
//! host's LAN IPs. External clients (the unified Rust native app, VS Code,
//! Python agents) must trust that CA to connect over `wss://`.
//!
//! This module mirrors that flow in one directory (by default
//! `<data>/airi-slint/server-channel/certs`):
//!
//! | File                  | Purpose                                   |
//! |-----------------------|-------------------------------------------|
//! | `websocket-ca-cert.pem` | CA certificate (distribute to clients)  |
//! | `websocket-ca-key.pem`  | CA private key (never leaves the host)  |
//! | `websocket-cert.pem`    | Server certificate (SAN-covered)        |
//! | `websocket-key.pem`     | Server private key                      |
//! | `cert-domains.json`     | Sidecar: exact SAN list the cert was    |
//! |                       | minted for (staleness detection)          |
//!
//! All file writes go through a sibling `<file>.tmp-<pid>` + rename, so a
//! crash never leaves a truncated canonical file. Private key files are
//! written `0600`. The leaf is renewed on SAN drift or when its key, validity
//! period or signature no longer checks out. Expiry is calendar-based (365
//! days for the leaf, 10 years for the CA).
//!
//! ## Why a sidecar instead of parsing the cert
//!
//! x509 SAN parsing would need an extra parser dependency for one string
//! comparison. The sidecar is written by the same code that signs the
//! certificate, so it is honest about the SAN set without trusting
//! third-party X.509 tooling. If the cert files are deleted but the sidecar
//! remains, the mismatch regenerates everything except the CA (or nothing,
//! if the CA is also gone).

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};

/// CA certificate PEM filename.
pub const CA_CERT_FILE: &str = "websocket-ca-cert.pem";
/// CA private key PEM filename.
pub const CA_KEY_FILE: &str = "websocket-ca-key.pem";
/// Server certificate PEM filename.
pub const CERT_FILE: &str = "websocket-cert.pem";
/// Server private key PEM filename.
pub const KEY_FILE: &str = "websocket-key.pem";
/// Sidecar recording the SAN list the server cert was minted for.
pub const DOMAINS_FILE: &str = "cert-domains.json";

/// How long a freshly minted leaf lives, in days.
const LEAF_VALIDITY_DAYS: i64 = 365;
/// How long a freshly minted CA lives, in days.
const CA_VALIDITY_DAYS: i64 = 3650;

/// Errors from certificate management.
#[derive(Debug)]
pub enum CertsError {
    /// Filesystem failure reading/writing the store.
    Io(io::Error),
    /// rcgen failed to construct or sign a certificate.
    Mint(rcgen::Error),
}

impl fmt::Display for CertsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cert store I/O: {e}"),
            Self::Mint(e) => write!(f, "certificate minting: {e}"),
        }
    }
}

impl std::error::Error for CertsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Mint(e) => Some(e),
        }
    }
}

impl From<io::Error> for CertsError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<rcgen::Error> for CertsError {
    fn from(e: rcgen::Error) -> Self {
        Self::Mint(e)
    }
}

/// The certificate set the gateway needs at listen time.
#[derive(Debug)]
pub struct CertBundle {
    /// Server certificate PEM (single cert, chain to CA is implicit).
    pub cert_pem: String,
    /// Server private key PEM (PKCS#8).
    pub key_pem: String,
    /// CA certificate PEM — ship this to clients for `wss://` trust.
    pub ca_cert_pem: String,
    /// SAN list the server certificate was minted for.
    pub domains: Vec<String>,
    /// True when the server certificate was minted during this call.
    pub generated: bool,
    /// True when the CA itself was minted during this call.
    pub ca_generated: bool,
}

/// The default SAN list: `localhost`, loopback IPs (v4 + v6), plus the
/// host's LAN IPs when enumerable (best-effort — failures just omit them).
/// `extra` covers the configured gateway hostname and any caller-supplied
/// names; all entries are deduplicated and sorted.
pub fn san_domains(extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    if let Ok(ips) = local_ip_address::list_afinet_netifas() {
        for (_name, ip) in ips {
            if !ip.is_loopback() {
                out.push(ip.to_string());
            }
        }
    }
    out.extend(extra.iter().cloned());
    out.sort();
    out.dedup();
    out
}

/// True when all four cert files exist (does not validate contents).
pub fn certs_exist(dir: &Path) -> bool {
    [CA_CERT_FILE, CA_KEY_FILE, CERT_FILE, KEY_FILE]
        .iter()
        .all(|f| dir.join(f).is_file())
}

/// Load the CA certificate PEM, if present.
pub fn ca_cert_pem(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join(CA_CERT_FILE)).ok()
}

fn sidecar_domains(dir: &Path) -> Option<Vec<String>> {
    let raw = fs::read_to_string(dir.join(DOMAINS_FILE)).ok()?;
    serde_json::from_str::<Vec<String>>(&raw).ok()
}

/// Write `contents` to `path` atomically: a sibling tmp file (`<file>.tmp-<pid>`)
/// is written first, then renamed onto `path`. A crash mid-sequence leaves at
/// most one stray tmp behind, never a truncated canonical file. When `private`
/// is set the file is created `0600` and tightened explicitly (a pre-existing
/// 0644 tmp would otherwise survive), mirroring `write_config` in config.rs.
fn atomic_write(path: &Path, contents: &str, private: bool) -> io::Result<()> {
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cert path has no file name",
        ));
    };
    let tmp = path.with_file_name(format!("{file_name}.tmp-{}", std::process::id()));
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if private {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(contents.as_bytes())?;
        } else {
            fs::write(&tmp, contents)?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = private;
        fs::write(&tmp, contents)?;
    }
    fs::rename(&tmp, path)
}

fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    atomic_write(path, contents, true)
}

/// Read one DER TLV at the start of `bytes`; returns the tag, the contents
/// range, and the total encoded length (header + contents).
fn tlv(bytes: &[u8]) -> Option<(u8, std::ops::Range<usize>, usize)> {
    let tag = *bytes.first()?;
    let first_len = *bytes.get(1)?;
    let (len, hdr) = if first_len & 0x80 == 0 {
        (first_len as usize, 2)
    } else {
        let n = (first_len & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let len_bytes = bytes.get(2..2 + n)?;
        let mut len = 0usize;
        for &b in len_bytes {
            len = (len << 8) | b as usize;
        }
        (len, 2 + n)
    };
    let end = hdr + len;
    if end > bytes.len() {
        return None;
    }
    Some((tag, hdr..end, end))
}

/// Extract the complete `subjectPublicKeyInfo` TLV from a DER-encoded
/// certificate. Hand-rolled walk (no x509 parser is a direct dependency of
/// this crate); any unexpected shape returns `None`, which callers treat as
/// "mismatch" — the fail-safe side is to re-mint.
fn spki_from_cert_der(der: &[u8]) -> Option<&[u8]> {
    let (tag, body, _) = tlv(der)?; // Certificate ::= SEQUENCE
    if tag != 0x30 {
        return None;
    }
    let cert = &der[body];
    let (tag, tbs_range, _) = tlv(cert)?; // tbsCertificate ::= SEQUENCE
    if tag != 0x30 {
        return None;
    }
    let mut tbs = &cert[tbs_range];
    // Optional [0] EXPLICIT version (v3 certs carry it).
    if let Some((0xa0, _, total)) = tlv(tbs) {
        tbs = &tbs[total..];
    }
    // serialNumber INTEGER, signature SEQUENCE, issuer Name, validity
    // SEQUENCE, subject Name SEQUENCE — the next SEQUENCE is the SPKI.
    for _ in 0..5 {
        let (_, _, total) = tlv(tbs)?;
        tbs = &tbs[total..];
    }
    let (tag, _, total) = tlv(tbs)?;
    if tag != 0x30 {
        return None;
    }
    Some(&tbs[..total])
}

/// True when the CA certificate PEM on disk carries the same public key as
/// `key` (compared as SPKI DER). Garbage PEMs, unparsable certs, and genuine
/// key mismatches all return `false`.
fn ca_cert_matches_key(ca_pem: &str, key: &KeyPair) -> bool {
    use rcgen::PublicKeyData;
    let Some(Ok(cert_der)) = rustls_pemfile::certs(&mut ca_pem.as_bytes()).next() else {
        return false;
    };
    let Some(cert_spki) = spki_from_cert_der(cert_der.as_ref()) else {
        return false;
    };
    cert_spki == key.subject_public_key_info().as_slice()
}

// The sidecar tracks SAN changes. Independently verify the on-disk leaf's
// key, issuance by this local CA, server usage and current validity window.
fn reusable_leaf(cert_path: &Path, key_path: &Path, ca_pem: &str) -> Option<(String, String)> {
    if !cert_path.is_file() || !key_path.is_file() {
        return None;
    }
    let cert_pem = fs::read_to_string(cert_path).ok()?;
    let key_pem = fs::read_to_string(key_path).ok()?;
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let pair = rustls::sign::CertifiedKey::from_der(
        rustls_certs(&cert_pem),
        rustls_key(&key_pem)?,
        &provider,
    )
    .ok()?;
    let leaf = rustls::server::ParsedCertificate::try_from(pair.cert.first()?).ok()?;
    let mut roots = rustls::RootCertStore::empty();
    let ca = rustls_pemfile::certs(&mut ca_pem.as_bytes()).next()?.ok()?;
    roots.add(ca).ok()?;
    rustls::client::verify_server_cert_signed_by_trust_anchor(
        &leaf,
        &roots,
        &[],
        rustls::pki_types::UnixTime::now(),
        provider.signature_verification_algorithms.all,
    )
    .ok()?;
    Some((cert_pem, key_pem))
}

/// Get a usable certificate set for `domains`, minting what is missing or
/// stale. The CA is reused when both CA files exist and parse; otherwise a
/// new CA is minted. The leaf is re-minted whenever the SAN sidecar differs
/// from `domains` or the stored leaf and key fail validation.
pub fn get_or_create_certs(dir: &Path, domains: &[String]) -> Result<CertBundle, CertsError> {
    fs::create_dir_all(dir)?;

    let mut domains = domains.to_vec();
    domains.sort();
    domains.dedup();

    let ca_cert_path = dir.join(CA_CERT_FILE);
    let ca_key_path = dir.join(CA_KEY_FILE);
    let cert_path = dir.join(CERT_FILE);
    let key_path = dir.join(KEY_FILE);

    let mut ca_generated = false;

    // --- CA: load or mint ---------------------------------------------------
    let ca = match (
        fs::read_to_string(&ca_cert_path),
        fs::read_to_string(&ca_key_path),
    ) {
        (Ok(ca_pem), Ok(ca_key_pem)) => match KeyPair::from_pem(&ca_key_pem) {
            Ok(key) => {
                if ca_cert_matches_key(&ca_pem, &key) {
                    Some((ca_pem, key))
                } else {
                    tracing::warn!(
                        "airi-channel: CA cert does not match CA key; reminting CA and leaf"
                    );
                    None
                }
            }
            Err(_) => {
                tracing::warn!("airi-channel: CA key unreadable, reminting CA");
                None
            }
        },
        _ => None,
    };

    let (ca_cert_pem, ca_key) = match ca {
        Some(pair) => pair,
        None => {
            let mut params = ca_params()?;
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.key_usages = vec![
                KeyUsagePurpose::KeyCertSign,
                KeyUsagePurpose::CrlSign,
                KeyUsagePurpose::DigitalSignature,
            ];
            set_validity_days(&mut params, CA_VALIDITY_DAYS);

            let key = KeyPair::generate()?;
            let cert = params.self_signed(&key)?;

            write_private(&ca_key_path, &key.serialize_pem())?;
            atomic_write(&ca_cert_path, &cert.pem(), false)?;
            ca_generated = true;
            (cert.pem(), key)
        }
    };

    // --- Leaf: reuse when SANs match -----------------------------------------
    if !ca_generated && sidecar_domains(dir).as_ref() == Some(&domains) {
        if let Some((cert_pem, key_pem)) = reusable_leaf(&cert_path, &key_path, &ca_cert_pem) {
            return Ok(CertBundle {
                cert_pem,
                key_pem,
                ca_cert_pem,
                domains,
                generated: false,
                ca_generated,
            });
        }
    }

    // --- Leaf: mint ----------------------------------------------------------
    let mut leaf = CertificateParams::new(domains.clone())?;
    leaf.is_ca = IsCa::NoCa;
    leaf.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "airi-gateway");
    dn.push(DnType::OrganizationName, "AIRI");
    leaf.distinguished_name = dn;
    set_validity_days(&mut leaf, LEAF_VALIDITY_DAYS);

    let issuer = rcgen::Issuer::new(ca_params()?, ca_key);
    let leaf_key = KeyPair::generate()?;
    let leaf_cert = leaf.signed_by(&leaf_key, &issuer)?;

    write_private(&key_path, &leaf_key.serialize_pem())?;
    atomic_write(&cert_path, &leaf_cert.pem(), false)?;
    atomic_write(
        &dir.join(DOMAINS_FILE),
        &serde_json::to_string_pretty(&domains).expect("domain list serializes"),
        false,
    )?;

    Ok(CertBundle {
        cert_pem: leaf_cert.pem(),
        key_pem: leaf_key.serialize_pem(),
        ca_cert_pem,
        domains,
        generated: true,
        ca_generated,
    })
}

/// Base params for the CA. Only the distinguished name is load-bearing for
/// leaf issuance (issuer DN); validity and key usages live in the minted
/// CA cert itself. Rebuilt identically at issuance time so reloaded CAs
/// produce leaves with the correct issuer field.
fn ca_params() -> Result<CertificateParams, rcgen::Error> {
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "AIRI Local Gateway CA");
    dn.push(DnType::OrganizationName, "AIRI");
    params.distinguished_name = dn;
    Ok(params)
}

fn set_validity_days(params: &mut CertificateParams, days: i64) {
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(5);
    params.not_after = now + time::Duration::days(days);
}

/// Parse a PEM certificate chain into rustls certificate DER blocks.
/// Accepts the leaf alone (the common case here) as well as a full chain.
pub fn rustls_certs(pem: &str) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    rustls_pemfile::certs(&mut pem.as_bytes())
        .filter_map(Result::ok)
        .collect()
}

/// Parse a PEM private key (PKCS#8 or PKCS#1) into rustls's key type.
pub fn rustls_key(pem: &str) -> Option<rustls::pki_types::PrivateKeyDer<'static>> {
    rustls_pemfile::private_key(&mut pem.as_bytes())
        .ok()
        .flatten()
}

/// Build a rustls `ServerConfig` for the gateway listener.
pub fn server_config(cert_pem: &str, key_pem: &str) -> Result<rustls::ServerConfig, rustls::Error> {
    let certs = rustls_certs(cert_pem);
    let key = rustls_key(key_pem).ok_or(rustls::Error::InvalidCertificate(
        rustls::CertificateError::BadEncoding,
    ))?;
    let mut config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    // The WS protocol does not use ALPN; leave it empty rather than
    // advertise h2 which we never speak.
    config.alpn_protocols = Vec::new();
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn san_domains_include_loopback_and_dedup() {
        let domains = san_domains(&[
            "example.internal".to_string(),
            "localhost".to_string(),
            "192.168.1.20".to_string(),
        ]);
        assert!(domains.contains(&"localhost".to_string()));
        assert!(domains.contains(&"127.0.0.1".to_string()));
        assert!(domains.contains(&"::1".to_string()));
        assert!(domains.contains(&"example.internal".to_string()));
        assert!(domains.contains(&"192.168.1.20".to_string()));
        let mut sorted = domains.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(domains, sorted);
    }

    #[test]
    fn san_domains_dedup_repeated_custom_interleaved_with_loopback_dups() {
        let domains = san_domains(&[
            "127.0.0.1".to_string(),
            "example.internal".to_string(),
            "::1".to_string(),
            "example.internal".to_string(),
            "localhost".to_string(),
            "127.0.0.1".to_string(),
            "::1".to_string(),
        ]);
        for expected in ["localhost", "127.0.0.1", "::1", "example.internal"] {
            assert_eq!(
                domains.iter().filter(|d| d.as_str() == expected).count(),
                1,
                "{expected} must appear exactly once in {domains:?}"
            );
        }
        let mut sorted = domains.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(domains, sorted);
    }

    #[test]
    fn mint_load_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let domains = vec!["localhost".to_string(), "127.0.0.1".to_string()];

        let first = get_or_create_certs(dir, &domains).unwrap();
        assert!(first.generated);
        assert!(first.ca_generated);
        assert!(certs_exist(dir));
        assert!(first.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(first.key_pem.contains("PRIVATE KEY"));
        assert!(first.ca_cert_pem.contains("BEGIN CERTIFICATE"));

        // Second call, same domains: everything reused.
        let second = get_or_create_certs(dir, &domains).unwrap();
        assert!(!second.generated);
        assert!(!second.ca_generated);
        assert_eq!(first.ca_cert_pem, second.ca_cert_pem);
        assert_eq!(first.cert_pem, second.cert_pem);
    }

    #[test]
    fn expired_or_corrupt_leaf_is_renewed_without_rotating_ca() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let domains = vec!["localhost".to_string()];
        let first = get_or_create_certs(dir, &domains).unwrap();
        let ca_pem = fs::read_to_string(dir.join(CA_KEY_FILE)).unwrap();
        let ca_key = KeyPair::from_pem(&ca_pem).unwrap();
        let issuer = rcgen::Issuer::new(ca_params().unwrap(), ca_key);
        let key = KeyPair::from_pem(&first.key_pem).unwrap();
        let mut expired = CertificateParams::new(domains.clone()).unwrap();
        expired.not_before = rcgen::date_time_ymd(2000, 1, 1);
        expired.not_after = rcgen::date_time_ymd(2001, 1, 1);
        let cert = expired.signed_by(&key, &issuer).unwrap();
        for (file, contents) in [
            (CERT_FILE, cert.pem()),
            (CERT_FILE, "malformed".to_owned()),
            (KEY_FILE, KeyPair::generate().unwrap().serialize_pem()),
        ] {
            fs::write(dir.join(file), contents).unwrap();
            let renewed = get_or_create_certs(dir, &domains).unwrap();
            assert!(renewed.generated);
            assert_eq!(renewed.ca_cert_pem, first.ca_cert_pem);
            let reloaded = get_or_create_certs(dir, &domains).unwrap();
            assert!(!reloaded.generated);
            assert_eq!(reloaded.cert_pem, renewed.cert_pem);
        }
    }

    #[test]
    fn san_change_remints_leaf_but_reuses_ca() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let first =
            get_or_create_certs(dir, &["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
        let second = get_or_create_certs(
            dir,
            &[
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "::1".to_string(),
            ],
        )
        .unwrap();
        assert!(second.generated);
        assert_eq!(first.ca_cert_pem, second.ca_cert_pem, "CA must be reused");
        assert_ne!(first.cert_pem, second.cert_pem, "leaf must be re-minted");
        assert_eq!(second.domains.len(), 3);
    }

    #[test]
    fn server_config_builds_from_generated_certs() {
        crate::install_default_crypto_provider();
        let tmp = tempfile::tempdir().unwrap();
        let bundle = get_or_create_certs(tmp.path(), &san_domains(&[])).unwrap();
        assert!(server_config(&bundle.cert_pem, &bundle.key_pem).is_ok());
    }

    #[test]
    fn mismatched_ca_cert_is_reminted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let domains = vec!["localhost".to_string()];

        let first = get_or_create_certs(dir, &domains).unwrap();
        assert!(first.ca_generated);

        // Overwrite the CA cert with a well-formed but unrelated CA cert;
        // keep the CA key on disk. The next load must detect the mismatch
        // and re-mint a self-consistent CA + leaf.
        let other_key = KeyPair::generate().unwrap();
        let mut other_params = ca_params().unwrap();
        other_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        set_validity_days(&mut other_params, CA_VALIDITY_DAYS);
        let other_cert = other_params.self_signed(&other_key).unwrap();
        fs::write(dir.join(CA_CERT_FILE), other_cert.pem()).unwrap();

        let second = get_or_create_certs(dir, &domains).unwrap();
        assert!(second.ca_generated, "mismatched CA must be re-minted");
        assert!(second.generated, "leaf must be re-minted with the new CA");
        let key = KeyPair::from_pem(&fs::read_to_string(dir.join(CA_KEY_FILE)).unwrap()).unwrap();
        assert!(ca_cert_matches_key(
            &fs::read_to_string(dir.join(CA_CERT_FILE)).unwrap(),
            &key
        ));
    }

    #[test]
    fn garbage_ca_cert_pem_is_reminted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let domains = vec!["localhost".to_string()];

        get_or_create_certs(dir, &domains).unwrap();
        // Keep the CA key; corrupt the cert beyond parseability.
        fs::write(
            dir.join(CA_CERT_FILE),
            "-----BEGIN CERTIFICATE-----\nnot base64!!!\n-----END CERTIFICATE-----\n",
        )
        .unwrap();

        let second = get_or_create_certs(dir, &domains).unwrap();
        assert!(second.ca_generated, "unparsable CA cert must be re-minted");
        assert!(second.generated);
    }

    #[test]
    fn private_key_rewrite_tightens_preexisting_0644() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("websocket-key.pem");
        fs::write(&path, "old key").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        write_private(&path, "new key").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "rewritten private key must be owner-only");
    }

    #[test]
    fn private_key_files_are_0600() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        get_or_create_certs(dir, &["localhost".to_string()]).unwrap();
        for file in [CA_KEY_FILE, KEY_FILE] {
            let mode = fs::metadata(dir.join(file)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{file} must be owner-only");
        }
    }
}

#[cfg(test)]
mod tdd_w100_tests {
    use super::*;

    #[test]
    fn tdd_missing_dir_reports_no_certs_and_no_ca() {
        let tmp = tempfile::tempdir().unwrap();
        let absent = tmp.path().join("not-created");
        assert!(!certs_exist(&absent));
        assert_eq!(ca_cert_pem(&absent), None);
        let empty = tmp.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert!(!certs_exist(&empty));
        assert_eq!(ca_cert_pem(&empty), None);
        for f in [CA_CERT_FILE, CA_KEY_FILE, CERT_FILE] {
            fs::write(empty.join(f), "x").unwrap();
            assert!(!certs_exist(&empty), "missing KEY_FILE must be false");
        }
        fs::write(empty.join(KEY_FILE), "x").unwrap();
        assert!(certs_exist(&empty));
    }

    #[test]
    fn tdd_rustls_parsers_reject_garbage_and_parse_generated() {
        assert!(rustls_certs("not a pem").is_empty());
        assert!(rustls_certs("").is_empty());
        assert!(rustls_key("not a pem").is_none());
        assert!(rustls_key("").is_none());
        let tmp = tempfile::tempdir().unwrap();
        let b = get_or_create_certs(tmp.path(), &["localhost".to_string()]).unwrap();
        assert_eq!(rustls_certs(&b.cert_pem).len(), 1);
        assert_eq!(rustls_certs(&b.ca_cert_pem).len(), 1);
        let chained = format!("{}{}", b.cert_pem, b.ca_cert_pem);
        assert_eq!(rustls_certs(&chained).len(), 2);
        assert!(rustls_key(&b.key_pem).is_some());
        // A cert PEM is not a private key and a key PEM is not a cert.
        assert!(rustls_key(&b.cert_pem).is_none());
        assert!(rustls_certs(&b.key_pem).is_empty());
    }

    #[test]
    fn tdd_server_config_errors_on_missing_key_or_mismatched_pair() {
        crate::install_default_crypto_provider();
        let tmp = tempfile::tempdir().unwrap();
        let b = get_or_create_certs(tmp.path(), &["localhost".to_string()]).unwrap();
        assert!(server_config(&b.cert_pem, "garbage").is_err());
        assert!(server_config("", &b.key_pem).is_err());
        assert!(server_config(&b.cert_pem, &b.key_pem).is_ok());
        // Unrelated fresh key does not match cert.
        let other = KeyPair::generate().unwrap();
        assert!(server_config(&b.cert_pem, &other.serialize_pem()).is_err());
        let cfg = server_config(&b.cert_pem, &b.key_pem).unwrap();
        assert!(cfg.alpn_protocols.is_empty());
    }

    #[test]
    fn tdd_certs_error_display_and_source() {
        let io_e = CertsError::from(io::Error::new(io::ErrorKind::NotFound, "missing store"));
        assert_eq!(io_e.to_string(), "cert store I/O: missing store");
        assert!(std::error::Error::source(&io_e).is_some());
        assert!(matches!(io_e, CertsError::Io(_)));
        // Mint variant via a real rcgen failure: unparsable key PEM.
        let rc_err = KeyPair::from_pem("not a pem").unwrap_err();
        let mint = CertsError::from(rc_err);
        let s = mint.to_string();
        assert!(s.starts_with("certificate minting: "), "{s}");
        assert!(std::error::Error::source(&mint).is_some());
        assert!(matches!(mint, CertsError::Mint(_)));
    }

    #[test]
    fn tdd_tlv_and_spki_reject_garbage_shapes() {
        assert_eq!(tlv(&[]), None);
        assert_eq!(tlv(&[0x30]), None);
        assert_eq!(tlv(&[0x30, 0x80, 0x00]), None); // indefinite length
        assert_eq!(tlv(&[0x30, 0x85, 0, 0, 0, 0, 0]), None); // >4 length bytes
        assert_eq!(tlv(&[0x30, 0x05, 0x00]), None); // truncated body
        let (tag, range, total) = tlv(&[0x02, 0x01, 0x2a]).unwrap();
        assert_eq!(tag, 0x02);
        assert_eq!(&[0x02, 0x01, 0x2a][range], [0x2a]);
        assert_eq!(total, 3);
        // long-form length
        let (tag2, range2, total2) = tlv(&[0x04, 0x81, 0x02, 0xaa, 0xbb]).unwrap();
        assert_eq!((tag2, range2, total2), (0x04, 3..5, 5));
        assert_eq!(spki_from_cert_der(&[]), None);
        assert_eq!(spki_from_cert_der(&[0x31, 0x00]), None); // not SEQUENCE
        assert_eq!(spki_from_cert_der(&[0x30, 0x00]), None);
        assert_eq!(spki_from_cert_der(&[0x30, 0x03, 0x02, 0x01, 0x01]), None);
    }

    #[test]
    fn tdd_ca_matches_key_false_for_garbage_and_other_key() {
        let tmp = tempfile::tempdir().unwrap();
        let b = get_or_create_certs(tmp.path(), &["localhost".to_string()]).unwrap();
        let own =
            KeyPair::from_pem(&fs::read_to_string(tmp.path().join(CA_KEY_FILE)).unwrap()).unwrap();
        assert!(ca_cert_matches_key(&b.ca_cert_pem, &own));
        assert!(!ca_cert_matches_key("garbage", &own));
        assert!(!ca_cert_matches_key("", &own));
        let other = KeyPair::generate().unwrap();
        assert!(!ca_cert_matches_key(&b.ca_cert_pem, &other));
    }

    #[test]
    fn tdd_duplicate_unsorted_domains_normalized_and_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let first = get_or_create_certs(
            dir,
            &[
                "b.example".to_string(),
                "a.example".to_string(),
                "b.example".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(
            first.domains,
            vec!["a.example".to_string(), "b.example".to_string()]
        );
        assert_eq!(sidecar_domains(dir), Some(first.domains.clone()));
        // Same set in different order/duplication reuses.
        let second =
            get_or_create_certs(dir, &["b.example".to_string(), "a.example".to_string()]).unwrap();
        assert!(!second.generated && !second.ca_generated);
        assert_eq!(first.cert_pem, second.cert_pem);
        // ca_cert_pem loads exactly minted CA.
        assert_eq!(ca_cert_pem(dir), Some(first.ca_cert_pem.clone()));
    }

    #[test]
    fn tdd_corrupt_sidecar_remints_leaf_reusing_ca() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let domains = vec!["localhost".to_string()];
        let first = get_or_create_certs(dir, &domains).unwrap();
        for corrupt in ["not json", "{\"a\":1}", "[1,2]", "\"localhost\""] {
            fs::write(dir.join(DOMAINS_FILE), corrupt).unwrap();
            assert_eq!(sidecar_domains(dir), None);
            let renewed = get_or_create_certs(dir, &domains).unwrap();
            assert!(
                renewed.generated,
                "corrupt sidecar {corrupt:?} must remint leaf"
            );
            assert!(!renewed.ca_generated);
            assert_eq!(renewed.ca_cert_pem, first.ca_cert_pem);
            assert_eq!(sidecar_domains(dir), Some(domains.clone()));
        }
    }

    #[test]
    fn tdd_corrupt_ca_key_remints_ca_and_leaf() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let domains = vec!["localhost".to_string()];
        let first = get_or_create_certs(dir, &domains).unwrap();
        fs::write(
            dir.join(CA_KEY_FILE),
            "-----BEGIN PRIVATE KEY-----\n!!!\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        let second = get_or_create_certs(dir, &domains).unwrap();
        assert!(second.ca_generated);
        assert!(second.generated);
        assert_ne!(second.ca_cert_pem, first.ca_cert_pem);
        // Result is self-consistent and reusable.
        let key = KeyPair::from_pem(&fs::read_to_string(dir.join(CA_KEY_FILE)).unwrap()).unwrap();
        assert!(ca_cert_matches_key(&second.ca_cert_pem, &key));
        let third = get_or_create_certs(dir, &domains).unwrap();
        assert!(!third.ca_generated && !third.generated);
    }

    #[test]
    fn tdd_get_or_create_on_file_as_dir_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a-file");
        fs::write(&file, "x").unwrap();
        let res = get_or_create_certs(&file, &["localhost".to_string()]);
        assert!(matches!(res, Err(CertsError::Io(_))));
    }
}
