//! Minimal native HTTP/1.1 + rustls client for direct remote mod catalog and
//! archive downloads without external HTTP client crates.
//!
//! Runs blocking DNS, TCP, TLS, and HTTP I/O on a short-lived detached
//! `glasnost-fetch` thread while the caller polls a channel every 50 ms so
//! cancellation or timeouts never stall the shared loader thread.

#![cfg(not(target_arch = "wasm32"))]

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};

use bytes::Bytes;
use flate2::read::GzDecoder;

use super::mod_fetch::{FetchError, FetchKind, FetchResponse};
use super::mod_url::ValidatedUrl;

/// Maximum response head size (status line + headers) accepted before aborting.
const MAX_HEAD_BYTES: usize = 32 * 1024;

/// Maximum number of HTTP response header lines accepted.
const MAX_HEADERS: usize = 128;

/// Maximum length of one chunk-size line in `Transfer-Encoding: chunked`.
const MAX_CHUNK_LINE_BYTES: usize = 128;

/// Per-address TCP connect timeout cap.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Per-read socket timeout so cancellation and deadlines are observed promptly.
const READ_TIMEOUT: Duration = Duration::from_millis(250);

/// Per-write socket timeout.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Caller polling interval on the result channel for prompt cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Downloads `url` using the system's native root certificates for HTTPS.
pub fn fetch(
    url: ValidatedUrl,
    kind: FetchKind,
    lifetime: Weak<()>,
) -> Result<FetchResponse, FetchError> {
    fetch_with_tls(url, kind, lifetime, None)
}

/// Downloads `url` with an optional custom [`rustls::ClientConfig`] (used in
/// tests for synthetic local HTTPS certificates).
pub(crate) fn fetch_with_tls(
    url: ValidatedUrl,
    kind: FetchKind,
    lifetime: Weak<()>,
    tls: Option<Arc<rustls::ClientConfig>>,
) -> Result<FetchResponse, FetchError> {
    if lifetime.upgrade().is_none() {
        return Err(FetchError::Cancelled);
    }
    let deadline = Instant::now() + Duration::from_millis(u64::from(kind.timeout_ms()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::sync_channel(1);

    let worker_cancel = Arc::clone(&cancel);
    let spawned = std::thread::Builder::new()
        .name("glasnost-fetch".into())
        .spawn(move || {
            let result = run_fetch(url, kind, deadline, tls, &worker_cancel);
            let _ = tx.try_send(result);
        });
    if let Err(e) = spawned {
        return Err(FetchError::Other(format!(
            "Could not start download thread: {e}"
        )));
    }

    loop {
        if lifetime.upgrade().is_none() {
            cancel.store(true, Ordering::Relaxed);
            return Err(FetchError::Cancelled);
        }
        let now = Instant::now();
        if now >= deadline {
            cancel.store(true, Ordering::Relaxed);
            return Err(FetchError::Timeout);
        }
        let wait = CANCEL_POLL.min(deadline.saturating_duration_since(now));
        match rx.recv_timeout(wait) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(FetchError::Other(
                    "Download worker stopped unexpectedly.".into(),
                ));
            }
        }
    }
}

fn check_cancel(cancel: &AtomicBool, deadline: Instant) -> Result<(), FetchError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(FetchError::Timeout);
    }
    Ok(())
}

fn retryable_io(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

fn default_tls_config() -> Result<Arc<rustls::ClientConfig>, FetchError> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    let res = CONFIG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        let (added, _) = roots.add_parsable_certificates(native.certs);
        if added == 0 {
            let reason = native
                .errors
                .first()
                .map(ToString::to_string)
                .unwrap_or_else(|| "no trusted system root certificates found".into());
            return Err(format!(
                "Could not load system TLS root certificates: {reason}"
            ));
        }
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS configuration error: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Arc::new(cfg))
    });
    res.clone().map_err(FetchError::Other)
}

enum HttpStream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for HttpStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for HttpStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentEncoding {
    Identity,
    Gzip,
}

struct ResponseHead {
    content_length: Option<usize>,
    chunked: bool,
    encoding: ContentEncoding,
}

fn run_fetch(
    url: ValidatedUrl,
    kind: FetchKind,
    deadline: Instant,
    tls: Option<Arc<rustls::ClientConfig>>,
    cancel: &AtomicBool,
) -> Result<FetchResponse, FetchError> {
    check_cancel(cancel, deadline)?;

    let addrs: Vec<_> = (url.host_for_connect(), url.port())
        .to_socket_addrs()
        .map_err(|e| FetchError::CorsOrNetwork(format!("DNS lookup failed: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(FetchError::CorsOrNetwork(
            "Host resolved to no network addresses.".into(),
        ));
    }

    // Enforce loopback DNS binding policy unconditionally.
    if url.is_localhost() {
        if addrs.iter().any(|a| !is_loopback_ip(a.ip())) {
            return Err(FetchError::InvalidUrl(
                "Localhost URL resolved to a non-loopback address.".into(),
            ));
        }
    } else if addrs.iter().any(|a| is_loopback_ip(a.ip())) {
        return Err(FetchError::InvalidUrl(
            "Remote HTTPS URL resolved to a loopback address.".into(),
        ));
    }

    let mut tcp = None;
    let mut last_err = None;
    for addr in addrs {
        check_cancel(cancel, deadline)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(FetchError::Timeout);
        }
        let step = CONNECT_TIMEOUT.min(remaining);
        match TcpStream::connect_timeout(&addr, step) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = match tcp {
        Some(s) => s,
        None => {
            let reason = last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "connection failed".into());
            return Err(FetchError::CorsOrNetwork(reason));
        }
    };

    tcp.set_read_timeout(Some(READ_TIMEOUT))
        .map_err(|e| FetchError::Other(format!("Failed to set read timeout: {e}")))?;
    tcp.set_write_timeout(Some(WRITE_TIMEOUT))
        .map_err(|e| FetchError::Other(format!("Failed to set write timeout: {e}")))?;
    let _ = tcp.set_nodelay(true);

    let mut stream = if url.is_https() {
        let config = match tls {
            Some(c) => c,
            None => default_tls_config()?,
        };
        let server_name =
            rustls::pki_types::ServerName::try_from(url.host_for_connect().to_owned())
                .map_err(|_| FetchError::InvalidUrl("Invalid TLS server name.".into()))?;
        let conn = rustls::ClientConnection::new(config, server_name)
            .map_err(|e| FetchError::CorsOrNetwork(format!("TLS initialization failed: {e}")))?;
        HttpStream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)))
    } else {
        HttpStream::Plain(tcp)
    };

    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Glasnost\r\nAccept: {}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        url.path_and_query(),
        url.host_header(),
        kind.accept(),
    );
    write_all_cancellable(&mut stream, request.as_bytes(), cancel, deadline)?;

    let (head_bytes, leftover) = read_head(&mut stream, cancel, deadline)?;
    let head = parse_head(&head_bytes)?;

    let max_bytes = kind.max_bytes();
    let mut reader = BufferedReader {
        stream: &mut stream,
        buf: leftover,
        pos: 0,
        cancel,
        deadline,
    };

    let wire = if head.chunked {
        read_chunked_body(&mut reader, max_bytes)?
    } else if let Some(expected) = head.content_length {
        if expected > max_bytes {
            return Err(FetchError::TooLarge { limit: max_bytes });
        }
        let mut body = Vec::with_capacity(expected.min(64 * 1024));
        reader.read_exact_into(&mut body, expected)?;
        body
    } else {
        let mut body = Vec::new();
        reader.read_to_eof_capped(&mut body, max_bytes)?;
        body
    };

    let body = match head.encoding {
        ContentEncoding::Identity => wire,
        ContentEncoding::Gzip => {
            check_cancel(cancel, deadline)?;
            let mut decoded = Vec::with_capacity(wire.len().min(64 * 1024));
            let mut gz = GzDecoder::new(wire.as_slice()).take(max_bytes as u64 + 1);
            gz.read_to_end(&mut decoded)
                .map_err(|_| FetchError::Other("Invalid gzip response body.".into()))?;
            if decoded.len() > max_bytes {
                return Err(FetchError::TooLarge { limit: max_bytes });
            }
            decoded
        }
    };

    Ok(FetchResponse {
        bytes: Bytes::from(body),
        url,
    })
}

fn write_all_cancellable(
    stream: &mut HttpStream,
    data: &[u8],
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(), FetchError> {
    let mut written = 0;
    while written < data.len() {
        check_cancel(cancel, deadline)?;
        match stream.write(&data[written..]) {
            Ok(0) => {
                return Err(FetchError::CorsOrNetwork(
                    "Connection closed while sending request.".into(),
                ));
            }
            Ok(n) => written += n,
            Err(e) if retryable_io(e.kind()) => continue,
            Err(e) => return Err(FetchError::CorsOrNetwork(e.to_string())),
        }
    }
    loop {
        check_cancel(cancel, deadline)?;
        match stream.flush() {
            Ok(()) => return Ok(()),
            Err(e) if retryable_io(e.kind()) => continue,
            Err(e) => return Err(FetchError::CorsOrNetwork(e.to_string())),
        }
    }
}

fn read_head(
    stream: &mut HttpStream,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(Vec<u8>, Vec<u8>), FetchError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 4096];
    loop {
        check_cancel(cancel, deadline)?;
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            let leftover = buf.split_off(pos + 4);
            buf.truncate(pos);
            return Ok((buf, leftover));
        }
        if buf.len() >= MAX_HEAD_BYTES {
            return Err(FetchError::Other(
                "HTTP response headers exceed 32 KiB limit.".into(),
            ));
        }
        let max_read = (MAX_HEAD_BYTES - buf.len()).min(tmp.len());
        match stream.read(&mut tmp[..max_read]) {
            Ok(0) => {
                return Err(FetchError::CorsOrNetwork(
                    "Connection closed before HTTP response headers completed.".into(),
                ));
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if retryable_io(e.kind()) => continue,
            Err(e) => return Err(FetchError::CorsOrNetwork(e.to_string())),
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_head(head_bytes: &[u8]) -> Result<ResponseHead, FetchError> {
    let text = std::str::from_utf8(head_bytes)
        .map_err(|_| FetchError::Other("HTTP response headers are not valid UTF-8.".into()))?;
    let mut lines = text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| FetchError::Other("Empty HTTP response.".into()))?;

    let rest = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))
        .ok_or_else(|| FetchError::Other("Unsupported HTTP response status line.".into()))?;
    let code_str = rest.split_ascii_whitespace().next().unwrap_or("");
    if code_str.len() != 3 || !code_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FetchError::Other("Malformed HTTP status code.".into()));
    }
    let status: u16 = code_str
        .parse()
        .map_err(|_| FetchError::Other("Malformed HTTP status code.".into()))?;

    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Err(FetchError::Redirect(
            "Redirects are not allowed for remote mod downloads; use the direct HTTPS URL.".into(),
        ));
    }
    if status != 200 {
        return Err(FetchError::HttpStatus(status));
    }

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut encoding = ContentEncoding::Identity;
    let mut header_count = 0usize;

    for line in lines {
        if line.is_empty() {
            continue;
        }
        header_count += 1;
        if header_count > MAX_HEADERS {
            return Err(FetchError::Other(
                "HTTP response exceeds maximum header count.".into(),
            ));
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(FetchError::Other("Unsupported folded HTTP header.".into()));
        }
        let Some((name, raw_val)) = line.split_once(':') else {
            return Err(FetchError::Other("Malformed HTTP response header.".into()));
        };
        let name = name.trim();
        let val = raw_val.trim();

        if name.eq_ignore_ascii_case("content-length") {
            if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                return Err(FetchError::Other("Invalid Content-Length header.".into()));
            }
            let parsed: usize = val
                .parse()
                .map_err(|_| FetchError::Other("Invalid Content-Length header.".into()))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(FetchError::Other(
                    "Conflicting Content-Length headers.".into(),
                ));
            }
            content_length = Some(parsed);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            for token in val.split(',') {
                let tok = token.trim().to_ascii_lowercase();
                if tok.is_empty() || tok == "identity" {
                    continue;
                }
                if tok == "chunked" {
                    chunked = true;
                } else {
                    return Err(FetchError::Other(format!(
                        "Unsupported Transfer-Encoding '{tok}'."
                    )));
                }
            }
        } else if name.eq_ignore_ascii_case("content-encoding") {
            for token in val.split(',') {
                let tok = token.trim().to_ascii_lowercase();
                if tok.is_empty() || tok == "identity" {
                    continue;
                }
                if tok == "gzip" || tok == "x-gzip" {
                    if encoding == ContentEncoding::Gzip {
                        return Err(FetchError::Other(
                            "Multiple Content-Encoding layers are not supported.".into(),
                        ));
                    }
                    encoding = ContentEncoding::Gzip;
                } else {
                    return Err(FetchError::Other(format!(
                        "Unsupported Content-Encoding '{tok}'."
                    )));
                }
            }
        }
    }

    Ok(ResponseHead {
        content_length,
        chunked,
        encoding,
    })
}

struct BufferedReader<'a> {
    stream: &'a mut HttpStream,
    buf: Vec<u8>,
    pos: usize,
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl BufferedReader<'_> {
    fn available(&self) -> &[u8] {
        &self.buf[self.pos..]
    }

    fn read_more(&mut self) -> Result<usize, FetchError> {
        if self.pos > 0 {
            if self.pos >= self.buf.len() {
                self.buf.clear();
            } else {
                self.buf.drain(..self.pos);
            }
            self.pos = 0;
        }
        let mut tmp = [0u8; 16 * 1024];
        loop {
            check_cancel(self.cancel, self.deadline)?;
            match self.stream.read(&mut tmp) {
                Ok(0) => return Ok(0),
                Ok(n) => {
                    self.buf.extend_from_slice(&tmp[..n]);
                    return Ok(n);
                }
                Err(e) if retryable_io(e.kind()) => continue,
                Err(e) => return Err(FetchError::CorsOrNetwork(e.to_string())),
            }
        }
    }

    fn read_line_crlf(&mut self, max_len: usize) -> Result<String, FetchError> {
        loop {
            if let Some(rel) = find_subslice(self.available(), b"\r\n") {
                if rel > max_len {
                    return Err(FetchError::Other("Chunked header line too long.".into()));
                }
                let line = std::str::from_utf8(&self.available()[..rel])
                    .map_err(|_| FetchError::Other("Invalid UTF-8 in chunked framing.".into()))?
                    .to_owned();
                self.pos += rel + 2;
                return Ok(line);
            }
            if self.available().len() > max_len + 2 {
                return Err(FetchError::Other("Chunked header line too long.".into()));
            }
            if self.read_more()? == 0 {
                return Err(FetchError::CorsOrNetwork(
                    "Connection closed in middle of chunked response.".into(),
                ));
            }
        }
    }

    fn read_exact_into(
        &mut self,
        dst: &mut Vec<u8>,
        mut remaining: usize,
    ) -> Result<(), FetchError> {
        while remaining > 0 {
            let avail = self.available();
            if !avail.is_empty() {
                let take = remaining.min(avail.len());
                dst.extend_from_slice(&avail[..take]);
                self.pos += take;
                remaining -= take;
                continue;
            }
            if self.read_more()? == 0 {
                return Err(FetchError::CorsOrNetwork(
                    "Connection closed before full response body was received.".into(),
                ));
            }
        }
        Ok(())
    }

    fn read_exact_bytes(&mut self, out: &mut [u8]) -> Result<(), FetchError> {
        let mut filled = 0;
        while filled < out.len() {
            let avail = self.available();
            if !avail.is_empty() {
                let take = (out.len() - filled).min(avail.len());
                out[filled..filled + take].copy_from_slice(&avail[..take]);
                self.pos += take;
                filled += take;
                continue;
            }
            if self.read_more()? == 0 {
                return Err(FetchError::CorsOrNetwork(
                    "Connection closed before chunk terminator.".into(),
                ));
            }
        }
        Ok(())
    }

    fn read_to_eof_capped(
        &mut self,
        dst: &mut Vec<u8>,
        max_bytes: usize,
    ) -> Result<(), FetchError> {
        loop {
            let avail = self.available();
            if !avail.is_empty() {
                if dst.len().saturating_add(avail.len()) > max_bytes {
                    return Err(FetchError::TooLarge { limit: max_bytes });
                }
                dst.extend_from_slice(avail);
                self.pos = self.buf.len();
            }
            if self.read_more()? == 0 {
                return Ok(());
            }
        }
    }
}

fn read_chunked_body(
    reader: &mut BufferedReader<'_>,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    let mut body = Vec::new();
    loop {
        let line = reader.read_line_crlf(MAX_CHUNK_LINE_BYTES)?;
        let size_part = line.split(';').next().unwrap_or("").trim();
        if size_part.is_empty() || !size_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FetchError::Other("Malformed HTTP chunk size.".into()));
        }
        let chunk_size = usize::from_str_radix(size_part, 16)
            .map_err(|_| FetchError::Other("HTTP chunk size overflow.".into()))?;
        if chunk_size == 0 {
            // Drain optional trailer headers (bounded).
            let mut trailers = 0usize;
            loop {
                let trailer = reader.read_line_crlf(MAX_HEAD_BYTES)?;
                if trailer.is_empty() {
                    break;
                }
                trailers += 1;
                if trailers > MAX_HEADERS {
                    return Err(FetchError::Other("Too many HTTP trailer headers.".into()));
                }
            }
            return Ok(body);
        }
        if body.len().saturating_add(chunk_size) > max_bytes {
            return Err(FetchError::TooLarge { limit: max_bytes });
        }
        reader.read_exact_into(&mut body, chunk_size)?;
        let mut crlf = [0u8; 2];
        reader.read_exact_bytes(&mut crlf)?;
        if &crlf != b"\r\n" {
            return Err(FetchError::Other("Malformed HTTP chunk terminator.".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    use super::*;
    use crate::game::mod_catalog::MAX_CATALOG_BYTES;

    // Synthetic EC P-256 certificate for 127.0.0.1 and localhost (valid 100 years,
    // trusted only by these unit tests; same synthetic test fixture style as link_tests.rs).
    const TEST_CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBmDCCAT6gAwIBAgIUJ6B46nWoGHrm1oTkxrsl9FWlDKEwCgYIKoZIzj0EAwIw
FDESMBAGA1UEAwwJbG9jYWxob3N0MCAXDTI2MTAyMjEyMzkxNloYDzIxMjYwOTI4
MTIzOTE2WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggqhkjO
PQMBBwNCAARJTDXB7n3rtu3kojNUlIlsguA+iJTCiqVnFwm4FwElVVpI79Gza9Gd
rruueU8sjdvaXIOcQ+gFhawzSHSvBIAko2wwajAdBgNVHQ4EFgQU+649eOdgX6wM
3yu0fHQtJWAwFW4wHwYDVR0jBBgwFoAU+649eOdgX6wM3yu0fHQtJWAwFW4wGgYD
VR0RBBMwEYIJbG9jYWxob3N0hwR/AAABMAwGA1UdEwEB/wQCMAAwCgYIKoZIzj0E
AwIDSAAwRQIhAP0KxnyepIHUVqB5yAEt0G5oMACVsaRuhZrHsJcmU/l1AiBHUii4
MwJQP8+bWUcEuWjCTfZwA24AwNeEntqLH8Wi/w==
-----END CERTIFICATE-----
";

    const TEST_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgmz1Dt2gZziL8Y/Lr
7fAKwan6ffR3uCKlYgo9YOOvqhehRANCAARJTDXB7n3rtu3kojNUlIlsguA+iJTC
iqVnFwm4FwElVVpI79Gza9GdrruueU8sjdvaXIOcQ+gFhawzSHSvBIAk
-----END PRIVATE KEY-----
";

    fn spawn_raw_server(response: Vec<u8>) -> (u16, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut req_buf = [0u8; 2048];
                let _ = sock.read(&mut req_buf);
                let _ = sock.write_all(&response);
                let _ = sock.flush();
            }
        });
        (port, handle)
    }

    #[test]
    fn plain_http_loopback_content_length_and_eof_delimited() {
        let body = br#"{"schema":1,"name":"Local","mods":[]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let mut raw = resp.into_bytes();
        raw.extend_from_slice(body);
        let (port, srv) = spawn_raw_server(raw);

        let token = Arc::new(());
        let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/catalog.json")).unwrap();
        let got = fetch(url.clone(), FetchKind::Catalog, Arc::downgrade(&token)).unwrap();
        assert_eq!(got.bytes.as_ref(), body);
        assert_eq!(got.url, url);
        srv.join().unwrap();

        // EOF-delimited without Content-Length.
        let mut eof_raw = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        eof_raw.extend_from_slice(body);
        let (port2, srv2) = spawn_raw_server(eof_raw);
        let url2 = ValidatedUrl::parse(&format!("http://127.0.0.1:{port2}/eof.json")).unwrap();
        let got2 = fetch(url2, FetchKind::Catalog, Arc::downgrade(&token)).unwrap();
        assert_eq!(got2.bytes.as_ref(), body);
        srv2.join().unwrap();
    }

    #[test]
    fn chunked_transfer_encoding_decodes_cleanly() {
        let raw = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Transfer-Encoding: chunked\r\n",
            "Connection: close\r\n\r\n",
            "5;ext=1\r\nHello\r\n",
            "7\r\n, world\r\n",
            "0\r\nX-Trailer: ok\r\n\r\n"
        )
        .as_bytes()
        .to_vec();
        let (port, srv) = spawn_raw_server(raw);
        let token = Arc::new(());
        let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/chunked")).unwrap();
        let got = fetch(url, FetchKind::Catalog, Arc::downgrade(&token)).unwrap();
        assert_eq!(got.bytes.as_ref(), b"Hello, world");
        srv.join().unwrap();
    }

    #[test]
    fn gzip_overhead_passes_and_gzip_bomb_is_rejected_with_too_large() {
        // Incompressible small payload where gzipped wire length > raw length.
        let payload: Vec<u8> = (0..128u8)
            .map(|i| i.wrapping_mul(73).wrapping_add(19))
            .collect();
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&payload).unwrap();
        let gz = enc.finish().unwrap();
        assert!(
            gz.len() > payload.len(),
            "expected gzip overhead on small random payload"
        );

        let mut raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            gz.len()
        )
        .into_bytes();
        raw.extend_from_slice(&gz);
        let (port, srv) = spawn_raw_server(raw);
        let token = Arc::new(());
        let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/small.zip")).unwrap();
        let got = fetch(url, FetchKind::ModZip, Arc::downgrade(&token)).unwrap();
        assert_eq!(got.bytes.as_ref(), payload.as_slice());
        srv.join().unwrap();

        // Gzip bomb: tiny compressed stream expanding past MAX_CATALOG_BYTES (512 KiB).
        let bomb_plain = vec![b'A'; MAX_CATALOG_BYTES + 4096];
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&bomb_plain).unwrap();
        let bomb_gz = enc.finish().unwrap();
        assert!(bomb_gz.len() < 4096);

        let mut bomb_raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bomb_gz.len()
        )
        .into_bytes();
        bomb_raw.extend_from_slice(&bomb_gz);
        let (port2, srv2) = spawn_raw_server(bomb_raw);
        let url2 = ValidatedUrl::parse(&format!("http://127.0.0.1:{port2}/bomb.json")).unwrap();
        let err = fetch(url2, FetchKind::Catalog, Arc::downgrade(&token)).unwrap_err();
        assert_eq!(
            err,
            FetchError::TooLarge {
                limit: MAX_CATALOG_BYTES
            }
        );
        srv2.join().unwrap();
    }

    #[test]
    fn redirects_and_http_error_statuses_are_rejected() {
        let token = Arc::new(());
        for code in [301, 302, 303, 307, 308] {
            let raw = format!(
                "HTTP/1.1 {code} Redirect\r\nLocation: https://example.com/other.zip\r\nContent-Length: 0\r\n\r\n"
            )
            .into_bytes();
            let (port, srv) = spawn_raw_server(raw);
            let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/r")).unwrap();
            let err = fetch(url, FetchKind::ModZip, Arc::downgrade(&token)).unwrap_err();
            assert!(
                matches!(err, FetchError::Redirect(_)),
                "code={code} err={err:?}"
            );
            srv.join().unwrap();
        }

        for code in [404, 500] {
            let raw = format!("HTTP/1.1 {code} Error\r\nContent-Length: 0\r\n\r\n").into_bytes();
            let (port, srv) = spawn_raw_server(raw);
            let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/e")).unwrap();
            let err = fetch(url, FetchKind::Catalog, Arc::downgrade(&token)).unwrap_err();
            assert_eq!(err, FetchError::HttpStatus(code));
            srv.join().unwrap();
        }
    }

    #[test]
    fn oversize_content_length_and_streaming_body_are_rejected() {
        let token = Arc::new(());
        // Upfront Content-Length > MAX_CATALOG_BYTES.
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            MAX_CATALOG_BYTES + 1
        )
        .into_bytes();
        let (port, srv) = spawn_raw_server(raw);
        let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/big.json")).unwrap();
        let err = fetch(url, FetchKind::Catalog, Arc::downgrade(&token)).unwrap_err();
        assert_eq!(
            err,
            FetchError::TooLarge {
                limit: MAX_CATALOG_BYTES
            }
        );
        srv.join().unwrap();

        // Streaming EOF-delimited body exceeding MAX_CATALOG_BYTES.
        let mut big = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        big.resize(big.len() + MAX_CATALOG_BYTES + 64, b'x');
        let (port2, srv2) = spawn_raw_server(big);
        let url2 = ValidatedUrl::parse(&format!("http://127.0.0.1:{port2}/stream.json")).unwrap();
        let err2 = fetch(url2, FetchKind::Catalog, Arc::downgrade(&token)).unwrap_err();
        assert_eq!(
            err2,
            FetchError::TooLarge {
                limit: MAX_CATALOG_BYTES
            }
        );
        srv2.join().unwrap();
    }

    #[test]
    fn stalled_connection_cancels_promptly_when_lifetime_drops() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let srv = std::thread::spawn(move || {
            if let Ok((_sock, _)) = listener.accept() {
                let _ = stop_rx.recv_timeout(Duration::from_secs(5));
            }
        });

        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        let (drop_tx, drop_rx) = mpsc::channel::<Instant>();
        let dropper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(token);
            let _ = drop_tx.send(Instant::now());
        });

        let url = ValidatedUrl::parse(&format!("http://127.0.0.1:{port}/hang")).unwrap();
        let err = fetch(url, FetchKind::Catalog, weak).unwrap_err();
        let finished = Instant::now();
        let dropped_at = drop_rx.recv().unwrap();
        assert_eq!(err, FetchError::Cancelled);
        assert!(
            finished.saturating_duration_since(dropped_at) < Duration::from_millis(500),
            "cancellation took too long"
        );

        let _ = stop_tx.send(());
        dropper.join().unwrap();
        srv.join().unwrap();
    }

    #[test]
    fn https_trusted_cert_succeeds_and_untrusted_cert_is_rejected() {
        let spawn_https = || {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let port = listener.local_addr().unwrap().port();
            let cert = CertificateDer::from_pem_slice(TEST_CERT.as_bytes()).unwrap();
            let key = PrivateKeyDer::from_pem_slice(TEST_KEY.as_bytes()).unwrap();
            let server_cfg = Arc::new(
                rustls::ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .unwrap(),
            );
            let handle = std::thread::spawn(move || {
                if let Ok((tcp, _)) = listener.accept() {
                    let conn = rustls::ServerConnection::new(server_cfg).unwrap();
                    let mut tls = rustls::StreamOwned::new(conn, tcp);
                    let mut buf = [0u8; 2048];
                    if tls.read(&mut buf).is_ok() {
                        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello https";
                        let _ = tls.write_all(resp);
                        let _ = tls.flush();
                    }
                }
            });
            (port, handle)
        };

        let token = Arc::new(());

        // 1. Trusted root cert succeeds over https://localhost:<port>/.
        let (port, srv) = spawn_https();
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(TEST_CERT.as_bytes()).unwrap())
            .unwrap();
        let trusted_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
        );
        let url = ValidatedUrl::parse(&format!("https://localhost:{port}/test.json")).unwrap();
        let got = fetch_with_tls(
            url,
            FetchKind::Catalog,
            Arc::downgrade(&token),
            Some(trusted_cfg),
        )
        .expect("trusted HTTPS download");
        assert_eq!(got.bytes.as_ref(), b"hello https");
        srv.join().unwrap();

        // 2. Untrusted root store rejects the self-signed certificate.
        let (port2, srv2) = spawn_https();
        let untrusted_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth(),
        );
        let url2 = ValidatedUrl::parse(&format!("https://localhost:{port2}/test.json")).unwrap();
        let err = fetch_with_tls(
            url2,
            FetchKind::Catalog,
            Arc::downgrade(&token),
            Some(untrusted_cfg),
        )
        .unwrap_err();
        assert!(matches!(err, FetchError::CorsOrNetwork(_)), "{err:?}");
        srv2.join().unwrap();
    }
}
