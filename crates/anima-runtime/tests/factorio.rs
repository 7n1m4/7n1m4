// SPDX-License-Identifier: MIT

use std::net::TcpListener;
use std::time::{Duration, Instant};

use anima_runtime::factorio::{Endpoint, ReachError, REACH_TIMEOUT};
use anima_runtime::{ProfilePaths, Runtime};

fn runtime() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    (directory, runtime)
}

fn listening() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

#[test]
fn malformed_hosts_and_ports_are_rejected_before_any_lookup() {
    for host in [
        "",
        "   ",
        "http://localhost",
        "host:34197",
        "a..b",
        "-a",
        "ho st",
        "9.9.9.9/24",
    ] {
        assert!(
            Endpoint::parse(host, 34197).is_err(),
            "accepted host {host:?}"
        );
    }
    assert!(Endpoint::parse("factorio.example", 0).is_err());
    assert!(Endpoint::parse("127.0.0.1", 0).is_err());
    for host in ["127.0.0.1", "::1", "factorio.example", "my-server.local"] {
        assert!(
            Endpoint::parse(host, 34197).is_ok(),
            "rejected host {host:?}"
        );
    }
}

#[tokio::test]
async fn invalid_endpoints_fail_without_dialing_anything() {
    let (_directory, runtime) = runtime();
    let handle = runtime.handle();
    for (host, port) in [("http://127.0.0.1", 34197), ("127.0.0.1", 0), ("", 1)] {
        let started = Instant::now();
        assert!(matches!(
            handle.check_factorio_reachability(host.into(), port).await,
            Err(ReachError::Invalid)
        ));
        assert!(started.elapsed() < Duration::from_millis(500));
    }
}

#[tokio::test]
async fn a_listening_loopback_server_is_reachable_and_a_closed_port_is_not() {
    let (_directory, runtime) = runtime();
    let handle = runtime.handle();

    let (listener, open_port) = listening();
    assert!(handle
        .check_factorio_reachability("127.0.0.1".into(), open_port)
        .await
        .unwrap());
    let (_stream, _) = listener.accept().unwrap();

    drop(listener);
    assert!(!handle
        .check_factorio_reachability("127.0.0.1".into(), open_port)
        .await
        .unwrap());
}

#[tokio::test]
async fn an_unresponsive_endpoint_settles_within_the_connect_bound() {
    let (_directory, runtime) = runtime();
    let handle = runtime.handle();
    // TEST-NET-1 is reserved for documentation, so nothing should answer there.
    // But network environments vary; the critical assertion is the time bound.
    let started = Instant::now();
    let _ = handle
        .check_factorio_reachability("192.0.2.1".into(), 34197)
        .await
        .unwrap();
    assert!(
        started.elapsed() < REACH_TIMEOUT + Duration::from_secs(2),
        "check took {:?}",
        started.elapsed()
    );
}
