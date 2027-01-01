//! Platform-neutral remote HTTP(S) fetch types, limits, and error reporting
//! for community mod catalogs and digest-pinned mod archives.

use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Weak};

use bytes::Bytes;

use super::mod_catalog::MAX_CATALOG_BYTES;
use super::mod_package::MAX_BYTES;
use super::mod_url::ValidatedUrl;

/// Request timeout in milliseconds for downloading a remote catalog JSON feed.
pub const CATALOG_TIMEOUT_MS: u32 = 15_000;

/// Request timeout in milliseconds for downloading a remote mod ZIP archive.
pub const MOD_TIMEOUT_MS: u32 = 60_000;

/// Kind of remote resource being fetched, defining transfer size cap, timeout,
/// and `Accept` header.
///
/// For [`FetchKind::ModZip`], the wire transfer cap stays at [`MAX_BYTES`]
/// (64 MiB) so gzip framing overhead never falsely rejects valid smaller ZIPs;
/// catalog `expected_bytes` is checked after HTTP transfer and decompression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchKind {
    /// Static-JSON community mod catalog feed (capped at [`MAX_CATALOG_BYTES`]).
    Catalog,
    /// Remote mod `.zip` archive (capped at [`MAX_BYTES`]).
    ModZip,
}

impl FetchKind {
    /// Maximum allowed response payload size in bytes.
    pub fn max_bytes(self) -> usize {
        match self {
            Self::Catalog => MAX_CATALOG_BYTES,
            Self::ModZip => MAX_BYTES,
        }
    }

    /// Maximum allowed request duration in milliseconds.
    pub fn timeout_ms(self) -> u32 {
        match self {
            Self::Catalog => CATALOG_TIMEOUT_MS,
            Self::ModZip => MOD_TIMEOUT_MS,
        }
    }

    /// HTTP `Accept` header sent with this request.
    pub fn accept(self) -> &'static str {
        match self {
            Self::Catalog => "application/json",
            Self::ModZip => "application/zip, application/octet-stream",
        }
    }
}

/// Successful remote HTTP(S) download payload.
#[derive(Clone, Debug)]
pub struct FetchResponse {
    /// Decoded response body bytes (bounded by [`FetchKind::max_bytes`]).
    pub bytes: Bytes,
    /// Validated URL that served the response.
    pub url: ValidatedUrl,
}

/// Failure modes for remote catalog and mod ZIP downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// The URL failed validation or DNS/IP security policy checks.
    InvalidUrl(String),
    /// Network failure, TLS failure, or browser CORS / redirect block.
    CorsOrNetwork(String),
    /// The server returned a non-200 HTTP status code (other than rejected 3xx redirects).
    HttpStatus(u16),
    /// The request exceeded [`FetchKind::timeout_ms`].
    Timeout,
    /// The response exceeded its maximum allowed byte limit.
    TooLarge {
        /// Hard byte limit enforced for this fetch kind.
        limit: usize,
    },
    /// The server responded with an HTTP redirect, which is disallowed.
    Redirect(String),
    /// The download was cancelled by the caller or UI teardown.
    Cancelled,
    /// Other protocol, framing, or platform transport error.
    Other(String),
}

impl FetchError {
    /// Returns a clear, single-line actionable message suitable for display in UI.
    pub fn user_message(&self) -> String {
        match self {
            Self::InvalidUrl(why) => format!("Invalid URL: {why}"),
            Self::CorsOrNetwork(why) => {
                if why.is_empty() {
                    "Download blocked or unreachable. Check network connection, direct HTTPS URL (redirects disallowed), and CORS Access-Control-Allow-Origin headers.".into()
                } else {
                    format!(
                        "Download failed ({why}). Check network connection, direct HTTPS URL (redirects disallowed), and CORS Access-Control-Allow-Origin headers."
                    )
                }
            }
            Self::HttpStatus(code) => format!("Server returned HTTP {code}."),
            Self::Timeout => "Download timed out. Try again or check the host.".into(),
            Self::TooLarge { limit } => {
                if *limit >= 1024 * 1024 {
                    format!(
                        "Download exceeds the {} MiB size limit.",
                        limit / (1024 * 1024)
                    )
                } else {
                    format!("Download exceeds the {} KiB size limit.", limit / 1024)
                }
            }
            Self::Redirect(why) => why.clone(),
            Self::Cancelled => "Download cancelled.".into(),
            Self::Other(why) => why.clone(),
        }
    }

    /// Returns whether retrying the same request may succeed without changing the URL.
    pub fn retryable(&self) -> bool {
        match self {
            Self::CorsOrNetwork(_) | Self::Timeout | Self::Other(_) => true,
            Self::HttpStatus(code) => matches!(code, 408 | 429 | 500..=599),
            Self::InvalidUrl(_) | Self::TooLarge { .. } | Self::Redirect(_) | Self::Cancelled => {
                false
            }
        }
    }
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

/// Convenience result alias for remote fetch operations.
pub type FetchResult = Result<FetchResponse, FetchError>;

/// Native blocking remote fetch function executed on the background loader thread.
#[cfg(not(target_arch = "wasm32"))]
pub type NativeFetchFn = Arc<
    dyn Fn(ValidatedUrl, FetchKind, Weak<()>) -> Result<FetchResponse, FetchError> + Send + Sync,
>;

/// Platform transport for downloading remote mod catalogs and ZIP archives.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct RemoteFetcher(pub NativeFetchFn);

#[cfg(not(target_arch = "wasm32"))]
impl RemoteFetcher {
    /// Returns the default native HTTP(S) transport backed by [`super::mod_fetch_native::fetch`].
    pub fn default_native() -> Self {
        Self(Arc::new(super::mod_fetch_native::fetch))
    }

    /// Executes one remote fetch request using this transport.
    pub fn fetch(
        &self,
        url: ValidatedUrl,
        kind: FetchKind,
        lifetime: Weak<()>,
    ) -> Result<FetchResponse, FetchError> {
        (self.0)(url, kind, lifetime)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl fmt::Debug for RemoteFetcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteFetcher").finish_non_exhaustive()
    }
}

/// Boxed future returned by the web platform's `fetch()` bridge.
#[cfg(target_arch = "wasm32")]
pub type WebFetchFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<FetchResponse, FetchError>>>>;

/// Web fetch entry point accepting a monotonic request ID, validated URL, and fetch kind.
#[cfg(target_arch = "wasm32")]
pub type WebFetchFn = fn(u64, ValidatedUrl, FetchKind) -> WebFetchFuture;

/// Web abort entry point cancelling an in-flight browser fetch by request ID.
#[cfg(target_arch = "wasm32")]
pub type WebAbortFn = fn(u64);

/// Platform transport for downloading remote mod catalogs and ZIP archives in browsers.
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
pub struct RemoteFetcher {
    /// Starts an asynchronous browser `fetch()` for the given request ID.
    pub fetch: WebFetchFn,
    /// Immediately aborts an in-flight browser `fetch()` by request ID.
    pub abort: WebAbortFn,
}

#[cfg(target_arch = "wasm32")]
impl fmt::Debug for RemoteFetcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteFetcher").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_kind_limits_and_retryable_classification() {
        assert_eq!(FetchKind::Catalog.max_bytes(), MAX_CATALOG_BYTES);
        assert_eq!(FetchKind::Catalog.timeout_ms(), CATALOG_TIMEOUT_MS);
        assert_eq!(FetchKind::Catalog.accept(), "application/json");

        assert_eq!(FetchKind::ModZip.max_bytes(), MAX_BYTES);
        assert_eq!(FetchKind::ModZip.timeout_ms(), MOD_TIMEOUT_MS);
        assert_eq!(
            FetchKind::ModZip.accept(),
            "application/zip, application/octet-stream"
        );

        assert!(FetchError::CorsOrNetwork("reset".into()).retryable());
        assert!(FetchError::Timeout.retryable());
        assert!(FetchError::HttpStatus(503).retryable());
        assert!(FetchError::HttpStatus(429).retryable());
        assert!(FetchError::HttpStatus(408).retryable());
        assert!(FetchError::Other("io".into()).retryable());

        assert!(!FetchError::InvalidUrl("bad".into()).retryable());
        assert!(!FetchError::TooLarge { limit: 1024 }.retryable());
        assert!(!FetchError::Redirect("no".into()).retryable());
        assert!(!FetchError::Cancelled.retryable());
        assert!(!FetchError::HttpStatus(404).retryable());
        assert!(!FetchError::HttpStatus(403).retryable());
    }
}
