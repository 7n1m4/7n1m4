// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the public `certs` API.
//!
//! Covers local CA/leaf cert minting, PEM validity, SAN hostname handling,
//! and idempotent reload from disk. Each test uses its own temp dir under /tmp.

use anima_channel::certs::{rustls_certs, rustls_key, CA_CERT_FILE, CA_KEY_FILE, KEY_FILE};
use anima_channel::{
    ca_cert_pem, certs_exist, get_or_create_certs, install_default_crypto_provider, san_domains,
    tls_server_config,
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn san_domains_contains_fixed_loopbacks_and_extras_sorted_deduped() {
    let domains = san_domains(&[
        "example.local".to_string(),
        "myhost.lan".to_string(),
        "example.local".to_string(),
    ]);
    for expected in [
        "localhost",
        "127.0.0.1",
        "::1",
        "example.local",
        "myhost.lan",
    ] {
        assert!(
            domains.iter().any(|d| d == expected),
            "{expected} missing in {domains:?}"
        );
    }
    assert!(
        domains.windows(2).all(|w| w[0] <= w[1]),
        "san_domains must be sorted: {domains:?}"
    );
    assert_eq!(
        domains
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        domains.len(),
        "san_domains must be deduped: {domains:?}"
    );
}

#[test]
fn mint_creates_all_files_and_valid_pems() {
    let _tmp = tempfile::tempdir().unwrap();
    let dir = _tmp.path().to_path_buf();
    let domains = vec!["127.0.0.1".to_string(), "localhost".to_string()];

    let bundle = get_or_create_certs(&dir, &domains).unwrap();
    assert!(bundle.generated);
    assert!(bundle.ca_generated);
    assert!(certs_exist(&dir));
    assert_eq!(bundle.domains, domains);
    assert!(bundle.cert_pem.contains("BEGIN CERTIFICATE"));
    assert!(bundle.key_pem.contains("PRIVATE KEY"));
    assert!(bundle.ca_cert_pem.contains("BEGIN CERTIFICATE"));
    assert_eq!(ca_cert_pem(&dir), Some(bundle.ca_cert_pem.clone()));

    #[cfg(unix)]
    {
        for file in [CA_KEY_FILE, KEY_FILE] {
            let mode = std::fs::metadata(dir.join(file))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{file} must be owner-only");
        }
    }
}

#[test]
fn idempotent_reload_from_disk_reuses_everything() {
    let _tmp = tempfile::tempdir().unwrap();
    let dir = _tmp.path().to_path_buf();
    let domains = vec!["localhost".to_string()];

    let first = get_or_create_certs(&dir, &domains).unwrap();
    assert!(first.generated);
    assert!(first.ca_generated);

    let second = get_or_create_certs(&dir, &domains).unwrap();
    assert!(
        !second.generated,
        "second call must not regenerate the leaf"
    );
    assert!(
        !second.ca_generated,
        "second call must not regenerate the CA"
    );
    assert_eq!(first.ca_cert_pem, second.ca_cert_pem);
    assert_eq!(first.cert_pem, second.cert_pem);
    assert_eq!(first.key_pem, second.key_pem);
    assert_eq!(first.domains, second.domains);
    assert!(certs_exist(&dir));
}

#[test]
fn san_change_remints_leaf_reuses_ca_and_updates_domains() {
    let _tmp = tempfile::tempdir().unwrap();
    let dir = _tmp.path().to_path_buf();
    let d1 = vec!["127.0.0.1".to_string(), "localhost".to_string()];
    let first = get_or_create_certs(&dir, &d1).unwrap();

    let d2 = vec![
        "127.0.0.1".to_string(),
        "example.local".to_string(),
        "localhost".to_string(),
    ];
    let second = get_or_create_certs(&dir, &d2).unwrap();

    assert!(second.generated, "SAN change must re-mint the leaf");
    assert!(!second.ca_generated, "CA must be reused on SAN change");
    assert_eq!(first.ca_cert_pem, second.ca_cert_pem);
    assert_ne!(
        first.cert_pem, second.cert_pem,
        "leaf must differ after SAN change"
    );
    assert_eq!(
        second.domains, d2,
        "bundle domains must reflect new SAN set"
    );
}

#[test]
fn ca_cert_pem_none_when_missing_some_when_present() {
    let _tmp = tempfile::tempdir().unwrap();
    let dir = _tmp.path().to_path_buf();
    assert!(!certs_exist(&dir));
    assert_eq!(ca_cert_pem(&dir), None, "no CA PEM before minting");

    let bundle = get_or_create_certs(&dir, &["localhost".to_string()]).unwrap();
    assert_eq!(
        ca_cert_pem(&dir),
        Some(bundle.ca_cert_pem.clone()),
        "ca_cert_pem must return the minted CA"
    );
    assert_eq!(
        ca_cert_pem(&dir),
        Some(std::fs::read_to_string(dir.join(CA_CERT_FILE)).unwrap()),
        "ca_cert_pem must match the on-disk CA file"
    );
}

#[test]
fn pem_validity_rustls_parsers_and_server_config_roundtrip() {
    install_default_crypto_provider();
    let _tmp = tempfile::tempdir().unwrap();
    let dir = _tmp.path().to_path_buf();
    let bundle = get_or_create_certs(&dir, &["localhost".to_string()]).unwrap();

    assert_eq!(
        rustls_certs(&bundle.cert_pem).len(),
        1,
        "leaf PEM parses as one cert"
    );
    assert_eq!(
        rustls_certs(&bundle.ca_cert_pem).len(),
        1,
        "CA PEM parses as one cert"
    );
    assert!(rustls_key(&bundle.key_pem).is_some(), "key PEM parses");

    // A cert PEM is not a private key and a key PEM is not a cert.
    assert!(rustls_key(&bundle.cert_pem).is_none());
    assert!(rustls_certs(&bundle.key_pem).is_empty());

    // Garbage is rejected.
    assert!(rustls_certs("not a pem").is_empty());
    assert!(rustls_certs("").is_empty());
    assert!(rustls_key("not a pem").is_none());
    assert!(rustls_key("").is_none());

    // rustls server config builds from the generated pair and advertises no ALPN.
    let cfg = tls_server_config(&bundle.cert_pem, &bundle.key_pem).unwrap();
    assert!(cfg.alpn_protocols.is_empty());
    assert!(tls_server_config(&bundle.cert_pem, "garbage").is_err());
    assert!(tls_server_config("", &bundle.key_pem).is_err());
}
