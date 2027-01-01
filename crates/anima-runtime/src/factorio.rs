// SPDX-License-Identifier: MIT

//! Explicit, bounded reachability probe for a saved Factorio server.
//!
//! Nothing here runs on a settings read or save: only the user's Check
//! reachability action opens a socket.

use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::{RuntimeError, RuntimeHandle};

/// Longest an explicit reachability check may spend connecting.
pub const REACH_TIMEOUT: Duration = Duration::from_secs(2);

/// At most this many resolved addresses are tried inside one check.
const MAX_ADDRESSES: usize = 4;

/// A host and port the app is willing to dial. No other value reaches a socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Trimmed host name or IP literal.
    pub host: String,
    /// Game server port.
    pub port: u16,
}

impl Endpoint {
    /// Reject malformed values before any lookup or connect attempt.
    pub fn parse(host: &str, port: u16) -> Result<Self, ReachError> {
        let host = host.trim();
        if port == 0 || !Self::valid_host(host) {
            return Err(ReachError::Invalid);
        }
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }

    /// Whether a host field is dialable at all, without requiring a port.
    pub fn valid_host(host: &str) -> bool {
        let host = host.trim();
        if host.is_empty() || host.len() > 253 {
            return false;
        }
        if host.parse::<IpAddr>().is_ok() {
            return true;
        }
        // A name only: no scheme, port, path or whitespace.
        host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    }
}

/// Failure of one explicit reachability check. An unreachable endpoint is a
/// result, not an error.
#[derive(Debug, thiserror::Error)]
pub enum ReachError {
    /// The host or port is not something the app will dial.
    #[error("Enter a server address and port between 1 and 65535.")]
    Invalid,
    /// The profile runtime is closed or its worker is unavailable.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl RuntimeHandle {
    /// One user-requested TCP connect with a two-second bound.
    ///
    /// `Ok(false)` covers refused, timed-out and unresolvable endpoints. Only
    /// malformed input is an error, and it is raised before any connect.
    pub async fn check_factorio_reachability(
        &self,
        host: String,
        port: u16,
    ) -> Result<bool, ReachError> {
        let endpoint = Endpoint::parse(&host, port)?;
        self.read(move |_| Ok(probe(&endpoint))).await
    }
}

fn probe(endpoint: &Endpoint) -> bool {
    let Ok(addresses) = (endpoint.host.as_str(), endpoint.port).to_socket_addrs() else {
        return false;
    };
    let deadline = Instant::now() + REACH_TIMEOUT;
    for address in addresses.take(MAX_ADDRESSES) {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        if TcpStream::connect_timeout(&address, remaining).is_ok() {
            return true;
        }
    }
    false
}
