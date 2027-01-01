// SPDX-License-Identifier: MIT

//! Deterministic integration tests for local CA minting, server cert
//! generation, SAN coverage, config persistence, and cert
//! regeneration/rotation in `anima_channel`.
//!
//! Every test uses a `tempfile::tempdir()` whose `TempDir` destructor cleans
//! up the directory on drop. Only the public `anima_channel` API is
//! exercised; no `#[allow]`, `#[ignore]`, or `dbg!`.

use std::fs;

use anima_channel::certs::{rustls_certs, rustls_key, server_config};
use anima_channel::config::load_or_heal;
use anima_channel::{
    ca_cert_pem, certs_exist, get_or_create_certs, install_default_crypto_provider, san_domains,
    CertsError,
};

/// Mint a fresh CA + leaf and assert every store file is produced with a
/// well-formed bundle.
#[test]
fn mint_ca_and_leaf_creates_all_store_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let domains = vec!["localhost".to_string(), "127.0.0.1".to_string()];

    let bundle = get_or_create_certs(dir, &domains).unwrap();

    assert!(bundle.generated, "first mint must mark the leaf generated");
    // `get_or_create_certs` sorts/dedups internally (see `san_domains`):
    // "127.0.0.1" sorts before "localhost".
    let mut expected = domains.clone();
    expected.sort();
    expected.dedup();
    assert_eq!(bundle.domains, expected);
    assert!(certs_exist(dir), "all four cert files must exist");
    assert!(
        fs::read_to_string(dir.join(anima_channel::certs::DOMAINS_FILE)).is_ok(),
        "sidecar must exist"
    );

    assert!(bundle.cert_pem.contains("BEGIN CERTIFICATE"));
    assert!(bundle.key_pem.contains("PRIVATE KEY"));
    assert!(bundle.ca_cert_pem.contains("BEGIN CERTIFICATE"));
    assert!(!bundle.cert_pem.is_empty());
    assert!(!bundle.key_pem.is_empty());
    assert!(!bundle.ca_cert_pem.is_empty());
}

/// Reloading persisted certs must return byte-identical material without
/// re-minting anything.
#[test]
fn reload_persisted_certs_is_byte_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let domains = vec!["localhost".to_string()];

    let first = get_or_create_certs(dir, &domains).unwrap();
    assert!(first.generated && first.ca_generated);

    let reloaded = get_or_create_certs(dir, &domains).unwrap();
    assert!(!reloaded.generated, "second call must reuse the leaf");
    assert!(!reloaded.ca_generated, "second call must reuse the CA");
    assert_eq!(first.cert_pem, reloaded.cert_pem);
    assert_eq!(first.key_pem, reloaded.key_pem);
    assert_eq!(first.ca_cert_pem, reloaded.ca_cert_pem);
    assert_eq!(first.domains, reloaded.domains);

    // The on-disk CA PEM loads exactly what was minted.
    assert_eq!(ca_cert_pem(dir), Some(first.ca_cert_pem.clone()));
}

/// A SAN change must re-mint only the leaf while reusing the CA (rotation
/// without CA rotation).
#[test]
fn san_change_rotates_leaf_only_reuses_ca() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let first =
        get_or_create_certs(dir, &["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
    assert!(first.generated && first.ca_generated);

    let second = get_or_create_certs(
        dir,
        &[
            "localhost".to_string(),
            "127.0.0.1".to_string(),
            "::1".to_string(),
        ],
    )
    .unwrap();
    assert!(second.generated, "SAN drift must re-mint the leaf");
    assert!(!second.ca_generated, "CA must be reused across rotation");
    assert_eq!(
        first.ca_cert_pem, second.ca_cert_pem,
        "CA PEM must be unchanged"
    );
    assert_ne!(first.cert_pem, second.cert_pem, "leaf PEM must change");
    assert_eq!(second.domains.len(), 3);
    assert!(second.domains.contains(&"::1".to_string()));
}

/// Deleting the leaf files (but keeping the CA) must regenerate the leaf
/// while reusing the CA.
#[test]
fn deleted_leaf_regenerates_without_rotating_ca() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let domains = vec!["localhost".to_string()];

    let first = get_or_create_certs(dir, &domains).unwrap();
    assert!(first.ca_generated);

    fs::remove_file(dir.join(anima_channel::certs::CERT_FILE)).unwrap();
    fs::remove_file(dir.join(anima_channel::certs::KEY_FILE)).unwrap();
    // Sidecar still matches `domains`; leaf files are gone so reuse fails.

    let rotated = get_or_create_certs(dir, &domains).unwrap();
    assert!(rotated.generated, "missing leaf must be re-minted");
    assert!(!rotated.ca_generated, "CA must survive leaf deletion");
    assert_eq!(
        first.ca_cert_pem, rotated.ca_cert_pem,
        "CA PEM must be unchanged"
    );
    assert_ne!(first.cert_pem, rotated.cert_pem, "leaf PEM must change");
}

/// A corrupt (unparsable) CA cert must trigger full CA + leaf regeneration,
/// and the result must be self-consistent and reusable afterwards.
#[test]
fn corrupt_ca_triggers_full_regeneration_and_self_consistent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let domains = vec!["localhost".to_string()];

    let first = get_or_create_certs(dir, &domains).unwrap();
    assert!(first.ca_generated);

    // Corrupt the CA cert PEM beyond parseability; keep the CA key.
    fs::write(
        dir.join(anima_channel::certs::CA_CERT_FILE),
        "-----BEGIN CERTIFICATE-----\nnot base64!!!\n-----END CERTIFICATE-----\n",
    )
    .unwrap();

    let second = get_or_create_certs(dir, &domains).unwrap();
    assert!(second.ca_generated, "unparsable CA cert must be re-minted");
    assert!(second.generated, "leaf must be re-minted with the new CA");
    assert_ne!(second.ca_cert_pem, first.ca_cert_pem);

    // The regenerated store must be self-consistent: a third call reuses
    // everything, and the CA cert matches the CA key.
    let third = get_or_create_certs(dir, &domains).unwrap();
    assert!(!third.ca_generated && !third.generated);
    assert_eq!(second.ca_cert_pem, third.ca_cert_pem);
    assert_eq!(second.cert_pem, third.cert_pem);
}

/// `san_domains` must always cover loopback (v4 + v6) and `localhost`, plus
/// any caller-supplied names, deduplicated and sorted.
#[test]
fn san_domains_covers_loopback_ips_and_extras() {
    let domains = san_domains(&[
        "myhost.local".to_string(),
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "myhost.local".to_string(),
    ]);

    assert!(domains.contains(&"localhost".to_string()));
    assert!(domains.contains(&"127.0.0.1".to_string()));
    assert!(domains.contains(&"::1".to_string()));
    assert!(domains.contains(&"myhost.local".to_string()));
    assert_eq!(
        domains.iter().filter(|d| d.as_str() == "localhost").count(),
        1,
        "localhost must appear exactly once"
    );
    assert_eq!(
        domains
            .iter()
            .filter(|d| d.as_str() == "myhost.local")
            .count(),
        1,
        "myhost.local must appear exactly once"
    );
    let mut sorted = domains.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(domains, sorted, "domains must be sorted and deduplicated");
}

/// Missing directories/files and invalid PEM must be reported as errors or
/// safe absences rather than panics or corrupt output.
#[test]
fn missing_files_and_invalid_pem_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let absent = tmp.path().join("does-not-exist");

    assert!(!certs_exist(&absent));
    assert_eq!(ca_cert_pem(&absent), None);

    // Invalid PEM inputs are rejected by the rustls parsers.
    assert!(rustls_certs("not a pem").is_empty());
    assert!(rustls_certs("").is_empty());
    assert!(rustls_key("not a pem").is_none());
    assert!(rustls_key("").is_none());
    assert!(server_config("garbage", "garbage").is_err());
    assert!(server_config("", "garbage").is_err());

    // A path that is a regular file (not a dir) cannot be turned into a
    // cert store.
    let file = tmp.path().join("a-file");
    fs::write(&file, "x").unwrap();
    let res = get_or_create_certs(&file, &["localhost".to_string()]);
    assert!(matches!(res, Err(CertsError::Io(_))));
}

/// The leaf certificate must verify against the locally minted CA as a
/// trust anchor (fingerprint/issuance validation), and the cert/key pair
/// must build a usable rustls server config.
#[test]
fn leaf_verifies_against_local_ca_and_builds_server_config() {
    install_default_crypto_provider();
    let tmp = tempfile::tempdir().unwrap();
    let bundle =
        get_or_create_certs(tmp.path(), &san_domains(&["myhost.local".to_string()])).unwrap();

    let ca_certs = rustls_certs(&bundle.ca_cert_pem);
    assert_eq!(ca_certs.len(), 1, "CA PEM must decode to one cert");
    let key = rustls_key(&bundle.key_pem).expect("server key PEM must decode");

    let _ = key; // cert/key pairing is validated by server_config below.
    let config = server_config(&bundle.cert_pem, &bundle.key_pem)
        .expect("matching cert/key must build a server config");
    assert!(config.alpn_protocols.is_empty());

    // Leaf verifies against the local CA as trust anchor.
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let leaf_der = rustls_certs(&bundle.cert_pem)
        .first()
        .cloned()
        .expect("leaf cert present");
    let leaf = rustls::server::ParsedCertificate::try_from(&leaf_der).expect("leaf cert parses");
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(ca_certs.first().cloned().expect("CA cert present"))
        .expect("CA added to trust store");
    rustls::client::verify_server_cert_signed_by_trust_anchor(
        &leaf,
        &roots,
        &[],
        rustls::pki_types::UnixTime::now(),
        provider.signature_verification_algorithms.all,
    )
    .expect("leaf must be signed by the local CA");
}

/// Config persistence: `tlsConfig` round-trips, the token is stable across
/// reloads, and a freshly healed config is fail-closed.
#[test]
fn tls_config_persistence_round_trips() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("server-channel").join("config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();

    fs::write(
        &path,
        r#"{ "hostname": "0.0.0.0", "authToken": "keep-me", "tlsConfig": {} }"#,
    )
    .unwrap();

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, "0.0.0.0");
    assert_eq!(cfg.auth_token, "keep-me");
    assert_eq!(cfg.tls_config, Some(serde_json::json!({})));

    // Token stable across reloads.
    assert_eq!(load_or_heal(&path).unwrap(), cfg);

    // A freshly healed (missing) config is fail-closed and loopback-bound.
    let fresh_path = tmp.path().join("fresh-config.json");
    let fresh = load_or_heal(&fresh_path).unwrap();
    assert_eq!(fresh.hostname, anima_channel::config::DEFAULT_HOSTNAME);
    assert_eq!(fresh.auth_token.len(), 36);
    assert_eq!(fresh.tls_config, None);
    assert_eq!(fresh.allow_actions, None);
}
