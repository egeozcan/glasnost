//! Strict HTTP(S) URL validation, relative resolution, and shareable deep-link
//! parsing for remote mod catalogs and digest-pinned mod downloads.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

/// Maximum accepted length of a remote mod or catalog URL in bytes.
pub const MAX_URL_BYTES: usize = 1024;

/// Transport scheme permitted for a [`ValidatedUrl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scheme {
    /// Plain HTTP, permitted only for explicit localhost development hosts.
    Http,
    /// HTTPS over TLS.
    Https,
}

impl Scheme {
    /// Lowercase scheme string (`"http"` or `"https"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    /// Standard TCP port for this scheme (`80` or `443`).
    pub fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

/// A validated, canonicalized HTTP(S) URL enforcing Glasnost's remote mod policy.
///
/// - `https://` is accepted for valid DNS hostnames, IPv4 addresses, and
///   bracketed IPv6 literals.
/// - `http://` is accepted **only** for explicit localhost development hosts
///   (`localhost`, `127.0.0.1`, or `[::1]`).
/// - Control characters, whitespace, non-ASCII bytes, backslashes in the
///   authority, embedded userinfo (`user:pass@`), fragments (`#...`), empty
///   hosts, invalid ports, and URLs longer than [`MAX_URL_BYTES`] are rejected.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValidatedUrl {
    canonical: String,
    scheme: Scheme,
    host: String,
    port: u16,
    path_and_query: String,
    is_ipv6: bool,
}

impl fmt::Display for ValidatedUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical)
    }
}

impl ValidatedUrl {
    /// Parses and validates an absolute `https://` or localhost `http://` URL.
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.is_empty() {
            return Err("URL cannot be empty.".into());
        }
        if raw.len() > MAX_URL_BYTES {
            return Err(format!("URL exceeds {MAX_URL_BYTES}-byte limit."));
        }
        if let Some(err) = check_uri_chars(raw) {
            return Err(err);
        }
        let Some((raw_scheme, after_scheme)) = raw.split_once("://") else {
            return Err("URL must use https:// (or http:// on localhost for development).".into());
        };
        let scheme = if raw_scheme.eq_ignore_ascii_case("https") {
            Scheme::Https
        } else if raw_scheme.eq_ignore_ascii_case("http") {
            Scheme::Http
        } else {
            return Err("Only https:// URLs (and http:// on localhost) are allowed.".into());
        };

        let authority_end = after_scheme.find(['/', '?']).unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        let rest = &after_scheme[authority_end..];

        if authority.is_empty() {
            return Err("URL is missing a host.".into());
        }
        if authority.contains('\\') {
            return Err("URL authority must not contain backslashes.".into());
        }
        if authority.contains('@') {
            return Err("URLs with embedded credentials are not allowed.".into());
        }

        let (host, raw_host, port, is_ipv6) = parse_authority(authority, scheme)?;
        if scheme == Scheme::Http && !is_explicit_dev_localhost(&host, raw_host, is_ipv6) {
            return Err(
                "Plain http:// URLs are allowed only for localhost, 127.0.0.1, or [::1]; use https://."
                    .into(),
            );
        }

        let path_and_query = if rest.is_empty() {
            "/".to_owned()
        } else if rest.starts_with('?') {
            format!("/{rest}")
        } else {
            rest.to_owned()
        };

        let host_header = format_host_header(&host, port, scheme, is_ipv6);
        let canonical = format!("{}://{host_header}{path_and_query}", scheme.as_str());
        if canonical.len() > MAX_URL_BYTES {
            return Err(format!("URL exceeds {MAX_URL_BYTES}-byte limit."));
        }

        Ok(Self {
            canonical,
            scheme,
            host,
            port,
            path_and_query,
            is_ipv6,
        })
    }

    /// Resolves `reference` (absolute, scheme-relative, root-relative,
    /// query-only, or path-relative) against this base URL and validates the
    /// result.
    ///
    /// A non-localhost origin is strictly prevented from referencing or
    /// resolving to any localhost target.
    pub fn resolve(&self, reference: &str) -> Result<Self, String> {
        if reference.is_empty() {
            return Err("URL reference cannot be empty.".into());
        }
        if reference.len() > MAX_URL_BYTES {
            return Err(format!("URL exceeds {MAX_URL_BYTES}-byte limit."));
        }
        if let Some(err) = check_uri_chars(reference) {
            return Err(err);
        }

        let target = if reference.starts_with("//") {
            let candidate = format!("{}:{reference}", self.scheme.as_str());
            Self::parse(&candidate)?
        } else if has_uri_scheme(reference) {
            Self::parse(reference)?
        } else if reference.starts_with('/') {
            let (raw_path, query) = split_query(reference);
            let norm_path = remove_dot_segments(raw_path);
            let candidate = format!(
                "{}://{}{}{}",
                self.scheme.as_str(),
                self.host_header(),
                norm_path,
                query
            );
            Self::parse(&candidate)?
        } else if reference.starts_with('?') {
            let (base_path, _) = split_query(&self.path_and_query);
            let candidate = format!(
                "{}://{}{}{}",
                self.scheme.as_str(),
                self.host_header(),
                base_path,
                reference
            );
            Self::parse(&candidate)?
        } else {
            let (rel_path, query) = split_query(reference);
            let (base_path, _) = split_query(&self.path_and_query);
            let base_dir = match base_path.rfind('/') {
                Some(idx) => &base_path[..=idx],
                None => "/",
            };
            let merged = format!("{base_dir}{rel_path}");
            let norm_path = remove_dot_segments(&merged);
            let candidate = format!(
                "{}://{}{}{}",
                self.scheme.as_str(),
                self.host_header(),
                norm_path,
                query
            );
            Self::parse(&candidate)?
        };

        if !self.is_localhost() && target.is_localhost() {
            return Err("Remote HTTPS origins cannot reference localhost URLs.".into());
        }
        Ok(target)
    }

    /// Canonical string representation of this URL.
    pub fn as_str(&self) -> &str {
        &self.canonical
    }

    /// Validated transport scheme.
    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// Lowercase host without IPv6 brackets (suitable for TCP connect and TLS SNI).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Lowercase host without IPv6 brackets for socket connections and TLS SNI.
    pub fn host_for_connect(&self) -> &str {
        &self.host
    }

    /// Formatted HTTP `Host` header value, bracketing IPv6 literals and
    /// appending `:port` whenever the port differs from the scheme default.
    pub fn host_header(&self) -> String {
        format_host_header(&self.host, self.port, self.scheme, self.is_ipv6)
    }

    /// Resolved TCP port (`80` or `443` when omitted in the input).
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Request target path and optional query string (always starts with `/`).
    pub fn path_and_query(&self) -> &str {
        &self.path_and_query
    }

    /// Returns whether this URL targets localhost or a loopback IP address.
    pub fn is_localhost(&self) -> bool {
        if self.host == "localhost" {
            return true;
        }
        if self.is_ipv6 {
            return self.host.parse::<Ipv6Addr>().is_ok_and(|ip| {
                ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            });
        }
        self.host
            .parse::<Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
    }

    /// Returns whether this URL uses `https://`.
    pub fn is_https(&self) -> bool {
        self.scheme == Scheme::Https
    }

    /// Returns whether the host is a bracketed IPv6 literal.
    pub fn is_ipv6_literal(&self) -> bool {
        self.is_ipv6
    }
}

/// A validated shareable deep link pointing to one SHA-256-pinned mod ZIP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModLink {
    /// Validated remote URL of the mod ZIP archive.
    pub url: ValidatedUrl,
    /// Normalized lowercase 64-character hex SHA-256 digest of the archive.
    pub sha256: String,
}

impl ModLink {
    /// Validates a mod URL (optionally resolved against `page_url`) and
    /// 64-character hex SHA-256 digest.
    pub fn parse(url: &str, sha256: &str, page_url: Option<&str>) -> Result<Self, String> {
        if url.is_empty() {
            return Err("?mod= requires a non-empty HTTPS mod URL.".into());
        }
        let normalized_sha = normalize_sha256(sha256)?;
        let validated = resolve_with_optional_page(url, page_url)?;
        Ok(Self {
            url: validated,
            sha256: normalized_sha,
        })
    }

    /// Formats a shareable query string (`?mod=<percent-encoded>&sha256=<hex>`).
    pub fn canonical_query(&self) -> String {
        format!(
            "?mod={}&sha256={}",
            percent_encode_query_value(self.url.as_str()),
            self.sha256
        )
    }
}

/// Parsed remote deep-link parameters extracted from startup query strings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupRemoteParams {
    /// Parsed `?mod=<url>&sha256=<hex>` link (or validation error if malformed/incomplete).
    pub mod_link: Option<Result<ModLink, String>>,
    /// Parsed `?catalog=<url>` feed URL (or validation error if malformed).
    pub catalog_url: Option<Result<ValidatedUrl, String>>,
}

/// Parses startup `?mod=...&sha256=...` and `?catalog=...` query parameters.
///
/// When `page_url` is `Some`, its `?query` and `#fragment` are stripped **before**
/// validating the base URL so arbitrarily long fragments (such as a 32 KiB
/// `#invite=` payload) never trip [`MAX_URL_BYTES`]. Both absolute and relative
/// `?mod=` and `?catalog=` values are routed through [`ValidatedUrl::resolve`]
/// against the stripped page base so hosted HTTPS origins uniformly reject
/// localhost targets.
pub fn parse_startup_params(search: &str, page_url: Option<&str>) -> StartupRemoteParams {
    let query = search.strip_prefix('?').unwrap_or(search);
    let query = query.split('#').next().unwrap_or(query);

    let mut mod_param: Option<Result<String, String>> = None;
    let mut sha_param: Option<Result<String, String>> = None;
    let mut catalog_param: Option<Result<String, String>> = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_val) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let Ok(key) = percent_decode(raw_key) else {
            continue;
        };
        match key.as_str() {
            "mod" => {
                if mod_param.is_some() {
                    mod_param = Some(Err("Duplicate ?mod= parameter.".into()));
                } else {
                    mod_param = Some(percent_decode(raw_val));
                }
            }
            "sha256" => {
                if sha_param.is_some() {
                    sha_param = Some(Err("Duplicate ?sha256= parameter.".into()));
                } else {
                    sha_param = Some(percent_decode(raw_val));
                }
            }
            "catalog" => {
                if catalog_param.is_some() {
                    catalog_param = Some(Err("Duplicate ?catalog= parameter.".into()));
                } else {
                    catalog_param = Some(percent_decode(raw_val));
                }
            }
            _ => {}
        }
    }

    let mut out = StartupRemoteParams::default();

    match (mod_param, sha_param) {
        (Some(mod_res), sha_opt) => {
            out.mod_link = Some((|| {
                let raw_mod = mod_res?;
                if raw_mod.is_empty() {
                    return Err("?mod= requires a non-empty HTTPS mod URL.".into());
                }
                let raw_sha = match sha_opt {
                    Some(res) => res?,
                    None => {
                        return Err(
                            "Shareable mod links require a 64-character hex ?sha256=<digest>."
                                .into(),
                        );
                    }
                };
                ModLink::parse(&raw_mod, &raw_sha, page_url)
            })());
        }
        (None, Some(_)) => {
            out.mod_link = Some(Err("?sha256= requires a ?mod=<url> parameter.".into()));
        }
        (None, None) => {}
    }

    if let Some(cat_res) = catalog_param {
        out.catalog_url = Some((|| {
            let raw_cat = cat_res?;
            if raw_cat.is_empty() {
                return Err("?catalog= requires a non-empty HTTPS catalog URL.".into());
            }
            resolve_with_optional_page(&raw_cat, page_url)
        })());
    }

    out
}

fn resolve_with_optional_page(raw: &str, page_url: Option<&str>) -> Result<ValidatedUrl, String> {
    if let Some(page) = page_url {
        // Strip ?query and #fragment before validating the page origin+path so
        // large unrelated fragments (e.g. 32 KiB #invite=...) never trip MAX_URL_BYTES.
        let origin_path = page.split(['?', '#']).next().unwrap_or(page);
        let base = ValidatedUrl::parse(origin_path)
            .map_err(|why| format!("Invalid page origin URL: {why}"))?;
        base.resolve(raw)
    } else {
        ValidatedUrl::parse(raw)
    }
}

fn normalize_sha256(raw: &str) -> Result<String, String> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Shareable mod links require a 64-character hex ?sha256=<digest>.".into());
    }
    Ok(raw.to_ascii_lowercase())
}

fn check_uri_chars(s: &str) -> Option<String> {
    for b in s.bytes() {
        if b == b'#' {
            return Some("URL fragments (#...) are not allowed.".into());
        }
        if b <= 0x20 || b >= 0x7F {
            return Some("URL contains whitespace, control, or non-ASCII characters.".into());
        }
    }
    None
}

fn has_uri_scheme(reference: &str) -> bool {
    let bytes = reference.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    for &b in &bytes[1..] {
        if b == b':' {
            return true;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
            return false;
        }
    }
    false
}

fn split_query(s: &str) -> (&str, &str) {
    match s.find('?') {
        Some(idx) => (&s[..idx], &s[idx..]),
        None => (s, ""),
    }
}

fn parse_authority(authority: &str, scheme: Scheme) -> Result<(String, &str, u16, bool), String> {
    if let Some(rest) = authority.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return Err("Malformed IPv6 host in URL.".into());
        };
        let raw_ipv6 = &rest[..end];
        if raw_ipv6.is_empty() || raw_ipv6.contains('%') {
            return Err("Invalid IPv6 host in URL.".into());
        }
        let addr: Ipv6Addr = raw_ipv6
            .parse()
            .map_err(|_| "Invalid IPv6 host in URL.".to_owned())?;
        let tail = &rest[end + 1..];
        let port = parse_optional_port(tail, scheme)?;
        return Ok((addr.to_string(), raw_ipv6, port, true));
    }

    if authority.contains('[') || authority.contains(']') {
        return Err("Malformed brackets in URL authority.".into());
    }

    let (raw_host, port) = match authority.split_once(':') {
        Some((h, p)) => {
            if p.contains(':') {
                return Err("IPv6 addresses must be enclosed in brackets.".into());
            }
            (h, parse_port(p)?)
        }
        None => (authority, scheme.default_port()),
    };

    if raw_host.is_empty() || raw_host.len() > 253 {
        return Err("URL host is empty or too long.".into());
    }
    let lower = raw_host.to_ascii_lowercase();
    validate_host(&lower)?;
    Ok((lower, raw_host, port, false))
}

fn parse_optional_port(tail: &str, scheme: Scheme) -> Result<u16, String> {
    if tail.is_empty() {
        return Ok(scheme.default_port());
    }
    let Some(port_str) = tail.strip_prefix(':') else {
        return Err("Unexpected characters after IPv6 host.".into());
    };
    parse_port(port_str)
}

fn parse_port(s: &str) -> Result<u16, String> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("URL port must be a number between 1 and 65535.".into());
    }
    let port: u16 = s
        .parse()
        .map_err(|_| "URL port must be a number between 1 and 65535.".to_owned())?;
    if port == 0 {
        return Err("URL port must be a number between 1 and 65535.".into());
    }
    Ok(port)
}

fn validate_host(host: &str) -> Result<(), String> {
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err("URL host has invalid dot placement.".into());
    }
    let labels: Vec<&str> = host.split('.').collect();
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err("URL host label is empty or too long.".into());
        }
        let bytes = label.as_bytes();
        if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
            return Err("URL host label cannot start or end with a hyphen.".into());
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        {
            return Err("URL host contains invalid characters.".into());
        }
    }

    // Reject numeric/shorthand/octal/hex IPv4 forms (e.g. 2130706433, 127.1, 0177.0.0.1, 0x7f000001).
    let last_label = labels[labels.len() - 1];
    let looks_numeric = labels.iter().all(|l| {
        l.bytes().all(|b| b.is_ascii_digit())
            || (l.starts_with("0x") && l.len() > 2 && l[2..].bytes().all(|b| b.is_ascii_hexdigit()))
    }) || last_label.bytes().all(|b| b.is_ascii_digit());

    if looks_numeric {
        if labels.len() != 4 {
            return Err("Invalid IPv4 host in URL.".into());
        }
        for label in &labels {
            if !label.bytes().all(|b| b.is_ascii_digit())
                || (label.len() > 1 && label.starts_with('0'))
                || label.parse::<u8>().is_err()
            {
                return Err("Invalid IPv4 host in URL.".into());
            }
        }
    }
    Ok(())
}

fn is_explicit_dev_localhost(host: &str, raw_host: &str, is_ipv6: bool) -> bool {
    if is_ipv6 {
        raw_host == "::1" && host == "::1"
    } else {
        host == "localhost" || host == "127.0.0.1"
    }
}

fn format_host_header(host: &str, port: u16, scheme: Scheme, is_ipv6: bool) -> String {
    let base = if is_ipv6 {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    if port == scheme.default_port() {
        base
    } else {
        format!("{base}:{port}")
    }
}

/// RFC 3986 Section 5.2.4 dot-segment removal.
fn remove_dot_segments(input: &str) -> String {
    let mut rest = input;
    let mut output = String::with_capacity(input.len());

    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("../") {
            rest = after;
        } else if let Some(after) = rest.strip_prefix("./") {
            rest = after;
        } else if rest.starts_with("/./") {
            rest = &rest[2..];
        } else if rest == "/." {
            rest = "/";
        } else if rest.starts_with("/../") {
            rest = &rest[3..];
            pop_last_segment(&mut output);
        } else if rest == "/.." {
            rest = "/";
            pop_last_segment(&mut output);
        } else if rest == "." || rest == ".." {
            rest = "";
        } else {
            let start = usize::from(rest.starts_with('/'));
            let end = rest[start..]
                .find('/')
                .map_or(rest.len(), |idx| start + idx);
            output.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }

    if !output.starts_with('/') {
        output.insert(0, '/');
    }
    output
}

fn pop_last_segment(output: &mut String) {
    if let Some(idx) = output.rfind('/') {
        output.truncate(idx);
    } else {
        output.clear();
    }
}

fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("Malformed percent-encoding in query parameter.".into());
            }
            let hi = hex_nibble(bytes[i + 1])
                .ok_or_else(|| "Malformed percent-encoding in query parameter.".to_owned())?;
            let lo = hex_nibble(bytes[i + 2])
                .ok_or_else(|| "Malformed percent-encoding in query parameter.".to_owned())?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Query parameter is not valid UTF-8.".to_owned())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_query_value(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_https_and_explicit_localhost_http_urls() {
        let https = ValidatedUrl::parse("HTTPS://Example.COM:443/mods/Field-Command.zip?v=1")
            .expect("valid https");
        assert_eq!(
            https.as_str(),
            "https://example.com/mods/Field-Command.zip?v=1"
        );
        assert_eq!(https.scheme(), Scheme::Https);
        assert!(https.is_https());
        assert!(!https.is_localhost());
        assert!(!https.is_ipv6_literal());
        assert_eq!(https.host(), "example.com");
        assert_eq!(https.host_for_connect(), "example.com");
        assert_eq!(https.host_header(), "example.com");
        assert_eq!(https.port(), 443);
        assert_eq!(https.path_and_query(), "/mods/Field-Command.zip?v=1");

        let custom_port = ValidatedUrl::parse("https://cdn.example.com:8443/a.zip").unwrap();
        assert_eq!(custom_port.port(), 8443);
        assert_eq!(custom_port.host_header(), "cdn.example.com:8443");

        let bare_origin = ValidatedUrl::parse("https://example.com").unwrap();
        assert_eq!(bare_origin.as_str(), "https://example.com/");
        assert_eq!(bare_origin.path_and_query(), "/");

        let ipv6_https = ValidatedUrl::parse("https://[2001:db8::1]:8443/catalog.json").unwrap();
        assert!(ipv6_https.is_ipv6_literal());
        assert!(!ipv6_https.is_localhost());
        assert_eq!(ipv6_https.host(), "2001:db8::1");
        assert_eq!(ipv6_https.host_header(), "[2001:db8::1]:8443");

        for local in [
            "http://localhost/mods/catalog.json",
            "http://LOCALHOST:8080/mods/catalog.json",
            "http://127.0.0.1:8080/mods/a.zip",
            "http://[::1]:8080/mods/a.zip",
            "http://[::1]/mods/a.zip",
        ] {
            let parsed = ValidatedUrl::parse(local).unwrap_or_else(|e| panic!("{local}: {e}"));
            assert_eq!(parsed.scheme(), Scheme::Http);
            assert!(!parsed.is_https());
            assert!(parsed.is_localhost(), "{local}");
        }
        let v6_local = ValidatedUrl::parse("http://[::1]:8080/a.zip").unwrap();
        assert!(v6_local.is_ipv6_literal());
        assert_eq!(v6_local.host(), "::1");
        assert_eq!(v6_local.host_header(), "[::1]:8080");
    }

    #[test]
    fn rejects_insecure_malformed_and_disallowed_urls() {
        let too_long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        let bad_urls = [
            "",
            too_long.as_str(),
            "http://example.com/a.zip",
            "http://127.0.0.2/a.zip",
            "http://0.0.0.0/a.zip",
            "http://localhost.evil.com/a.zip",
            "http://192.168.1.10/a.zip",
            "http://10.0.0.1/a.zip",
            "http://[0:0:0:0:0:0:0:1]/a.zip",
            "http://[::ffff:127.0.0.1]/a.zip",
            "http://2130706433/a.zip",
            "http://127.1/a.zip",
            "http://0177.0.0.1/a.zip",
            "file:///etc/passwd",
            "data:application/zip;base64,UEs=",
            "javascript:alert(1)",
            "ftp://example.com/a.zip",
            "blob:https://example.com/123",
            "https://user:pass@example.com/a.zip",
            "https://user@example.com/a.zip",
            "https://example.com\\@evil.com/a.zip",
            "https://evil.com\\path/a.zip",
            "https://example.com/a.zip#frag",
            "https://example.com/a b.zip",
            "https://example.com/a\r\nb.zip",
            "https://example.com/a\x00b.zip",
            "https:///missing-host",
            "https://:443/missing-host",
            "https://example.com:0/a.zip",
            "https://example.com:70000/a.zip",
            "https://example.com:abc/a.zip",
            "https://::1/unbracketed.zip",
            "https://[::1%25eth0]/zone.zip",
            "https://example..com/a.zip",
            "https://-bad.example.com/a.zip",
            "https://example.com./trailing-dot.zip",
        ];
        for bad in bad_urls {
            assert!(
                ValidatedUrl::parse(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn resolve_handles_relative_forms_and_blocks_remote_to_localhost() {
        let remote =
            ValidatedUrl::parse("https://egeozcan.github.io/glasnost/mods/catalog.json").unwrap();
        assert_eq!(
            remote.resolve("Field-Command.zip").unwrap().as_str(),
            "https://egeozcan.github.io/glasnost/mods/Field-Command.zip"
        );
        assert_eq!(
            remote
                .resolve("./sub/../Field-Command.zip?v=2")
                .unwrap()
                .as_str(),
            "https://egeozcan.github.io/glasnost/mods/Field-Command.zip?v=2"
        );
        assert_eq!(
            remote.resolve("../assets/narrows.png").unwrap().as_str(),
            "https://egeozcan.github.io/glasnost/assets/narrows.png"
        );
        assert_eq!(
            remote.resolve("/other/mod.zip").unwrap().as_str(),
            "https://egeozcan.github.io/other/mod.zip"
        );
        assert_eq!(
            remote
                .resolve("//cdn.example.com/mods/a.zip")
                .unwrap()
                .as_str(),
            "https://cdn.example.com/mods/a.zip"
        );
        assert_eq!(
            remote
                .resolve("https://other.example.com/x.zip")
                .unwrap()
                .as_str(),
            "https://other.example.com/x.zip"
        );

        // Remote HTTPS origin MUST reject localhost targets across all reference forms.
        for local_ref in [
            "http://localhost:8080/a.zip",
            "https://localhost/a.zip",
            "http://127.0.0.1:8080/a.zip",
            "https://127.0.0.1/a.zip",
            "https://127.0.0.2/a.zip",
            "http://[::1]:8080/a.zip",
            "https://[::1]/a.zip",
            "//localhost/a.zip",
            "//127.0.0.1/a.zip",
            "//[::1]/a.zip",
        ] {
            assert!(
                remote.resolve(local_ref).is_err(),
                "remote origin must reject {local_ref:?}"
            );
        }

        // Localhost dev origin may resolve both relative localhost URLs and remote HTTPS URLs.
        let local = ValidatedUrl::parse("http://localhost:8080/play/").unwrap();
        assert_eq!(
            local.resolve("../mods/Field-Command.zip").unwrap().as_str(),
            "http://localhost:8080/mods/Field-Command.zip"
        );
        assert_eq!(
            local
                .resolve("https://example.com/mod.zip")
                .unwrap()
                .as_str(),
            "https://example.com/mod.zip"
        );
    }

    #[test]
    fn startup_params_strip_large_page_fragment_and_enforce_strict_rules() {
        let sha_upper = "A".repeat(64);
        let sha_lower = "a".repeat(64);

        // 32 KiB #invite=... fragment in location.href must never trip MAX_URL_BYTES.
        let huge_page = format!(
            "https://egeozcan.github.io/glasnost/play/?unrelated=1#invite={}",
            "X".repeat(32 * 1024)
        );
        let params = parse_startup_params(
            &format!("?mod=..%2Fmods%2FField-Command.zip&sha256={sha_upper}"),
            Some(&huge_page),
        );
        let link = params.mod_link.expect("mod link").expect("valid link");
        assert_eq!(
            link.url.as_str(),
            "https://egeozcan.github.io/glasnost/mods/Field-Command.zip"
        );
        assert_eq!(link.sha256, sha_lower);
        assert!(params.catalog_url.is_none());

        // Canonical query round-trips cleanly.
        let query = link.canonical_query();
        let round = parse_startup_params(&query, Some(&huge_page));
        assert_eq!(round.mod_link, Some(Ok(link)));

        // Hosted HTTPS page rejects BOTH absolute and relative localhost ?mod= and ?catalog=.
        let local_mod = parse_startup_params(
            &format!("?mod=http%3A%2F%2Flocalhost%3A8000%2Fa.zip&sha256={sha_lower}"),
            Some("https://egeozcan.github.io/glasnost/play/"),
        );
        assert!(local_mod.mod_link.unwrap().is_err());

        let local_cat = parse_startup_params(
            "?catalog=https%3A%2F%2F127.0.0.1%2Fcatalog.json",
            Some("https://egeozcan.github.io/glasnost/play/"),
        );
        assert!(local_cat.catalog_url.unwrap().is_err());

        // Present-but-empty parameters produce explicit Some(Err(...)).
        let empty_mod = parse_startup_params("?mod=&sha256=abc", None);
        assert!(empty_mod.mod_link.unwrap().is_err());

        let empty_sha = parse_startup_params("?mod=https://example.com/a.zip&sha256=", None);
        assert!(empty_sha.mod_link.unwrap().is_err());

        let empty_cat = parse_startup_params("?catalog=", None);
        assert!(empty_cat.catalog_url.unwrap().is_err());

        // Missing sha256 or dangling sha256 without mod both error explicitly.
        let no_sha = parse_startup_params("?mod=https://example.com/a.zip", None);
        assert!(no_sha.mod_link.unwrap().is_err());

        let only_sha = parse_startup_params(&format!("?sha256={sha_lower}"), None);
        assert!(only_sha.mod_link.unwrap().is_err());

        let only_empty_sha = parse_startup_params("?sha256=", None);
        assert!(only_empty_sha.mod_link.unwrap().is_err());

        // Malformed percent escapes are rejected cleanly.
        let bad_pct = parse_startup_params(
            &format!("?mod=https://example.com/%ZZ&sha256={sha_lower}"),
            None,
        );
        assert!(bad_pct.mod_link.unwrap().is_err());

        let bad_utf8 = parse_startup_params("?catalog=https://example.com/%FF", None);
        assert!(bad_utf8.catalog_url.unwrap().is_err());

        // Unrelated query strings return empty StartupRemoteParams even with an unusual page_url.
        let none = parse_startup_params("?foo=bar", Some("file:///not-http"));
        assert_eq!(none, StartupRemoteParams::default());
    }
}
