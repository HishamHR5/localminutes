//! Network guard (hard constraint 1).
//!
//! At runtime the app may connect only to the local machine. Every HTTP client
//! in the app must call [`ensure_local_url`] before it sends a request.

use std::net::IpAddr;

use thiserror::Error;
use url::{Host, Url};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum NetGuardError {
    #[error("invalid URL {url:?}: {reason}")]
    Invalid { url: String, reason: String },
    #[error("refused connection to non-local host {host:?}: LocalMinutes connects only to 127.0.0.1 / localhost")]
    NonLocalHost { host: String },
    #[error("refused URL scheme {scheme:?}: only http is allowed for local services")]
    Scheme { scheme: String },
}

/// Parses `raw` and returns it only if it points to the local machine.
///
/// Allowed hosts: `localhost`, `127.0.0.0/8`, `::1`. Allowed scheme: `http`.
/// User names and passwords in the URL are refused, because they can hide the
/// real host from a human reader.
pub fn ensure_local_url(raw: &str) -> Result<Url, NetGuardError> {
    let url = Url::parse(raw).map_err(|e| NetGuardError::Invalid { url: raw.to_string(), reason: e.to_string() })?;
    if url.scheme() != "http" {
        return Err(NetGuardError::Scheme { scheme: url.scheme().to_string() });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(NetGuardError::Invalid { url: raw.to_string(), reason: "credentials in the URL are not allowed".into() });
    }
    let local = match url.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    };
    if !local {
        return Err(NetGuardError::NonLocalHost { host: url.host_str().unwrap_or_default().to_string() });
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_local() {
        for ok in [
            "http://127.0.0.1:11434",
            "http://127.0.0.1:11434/api/chat",
            "http://localhost:11434/api/tags",
            "http://LOCALHOST:1",
            "http://127.0.0.2:80",
            "http://[::1]:11434/",
        ] {
            assert!(ensure_local_url(ok).is_ok(), "{ok} must be allowed");
        }
    }

    #[test]
    fn refuses_remote() {
        for bad in [
            "http://example.com",
            "http://10.0.0.5:11434",
            "http://192.168.1.2:11434",
            "http://0.0.0.0:11434",
            "http://localhost.example.com",
            "http://127.0.0.1.nip.io",
            "http://user@127.0.0.1@evil.com",
            "https://127.0.0.1:11434",
            "ftp://127.0.0.1",
            "file:///etc/passwd",
            "not a url",
        ] {
            assert!(ensure_local_url(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn refuses_credentials() {
        assert!(matches!(ensure_local_url("http://a:b@127.0.0.1:11434"), Err(NetGuardError::Invalid { .. })));
    }
}
