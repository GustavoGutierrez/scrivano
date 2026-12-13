//! The real transport: HTTPS only (redirects included) with `ureq` and rustls, a generic
//! `User-Agent` that says nothing about the person, no tokens or cookies, and the
//! system proxy (`HTTPS_PROXY`, `ALL_PROXY`) when one is set: the connection goes
//! through it with `CONNECT`, so TLS still ends at the real server.

use std::time::Duration;

use super::download::{Body, DownloadError, Fetch};

/// `ureq` over HTTPS.
pub struct UreqFetch {
    agent: ureq::Agent,
}

impl UreqFetch {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .https_only(true)
            .try_proxy_from_env(true)
            .redirects(5)
            .timeout_connect(Duration::from_secs(20))
            // A large file takes its time: only a silent connection is an error.
            .timeout_read(Duration::from_secs(60))
            .user_agent(concat!("Scrivano/", env!("CARGO_PKG_VERSION")))
            .build();
        Self { agent }
    }
}

impl Default for UreqFetch {
    fn default() -> Self {
        Self::new()
    }
}

/// The offset a `206` answer starts at (`Content-Range: bytes 100-199/200`).
pub fn content_range_start(header: &str) -> Option<u64> {
    header
        .trim()
        .strip_prefix("bytes ")?
        .split('-')
        .next()?
        .trim()
        .parse()
        .ok()
}

impl Fetch for UreqFetch {
    fn open(&self, url: &str, from: u64) -> Result<Body, DownloadError> {
        let mut request = self.agent.get(url);
        if from > 0 {
            // With a range ureq asks for the plain bytes (no compression).
            request = request.set("Range", &format!("bytes={from}-"));
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(code, _)) => return Err(DownloadError::Http(code)),
            Err(ureq::Error::Transport(_)) => return Err(DownloadError::Offline),
        };
        let start = match response.status() {
            200 => 0,
            206 => response
                .header("Content-Range")
                .and_then(content_range_start)
                .filter(|start| *start == from)
                .ok_or(DownloadError::Http(206))?,
            other => return Err(DownloadError::Http(other)),
        };
        Ok(Body {
            start,
            reader: Box::new(response.into_reader()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_ranges_are_parsed() {
        assert_eq!(content_range_start("bytes 100-199/200"), Some(100));
        assert_eq!(content_range_start(" bytes 0-9/10"), Some(0));
        assert_eq!(content_range_start("bytes */200"), None);
        assert_eq!(content_range_start("items 1-2/3"), None);
    }

    #[test]
    fn plain_http_is_refused_without_touching_the_network() {
        let result = UreqFetch::new().open("http://127.0.0.1:9/x", 0);
        assert!(result.is_err());
    }
}
