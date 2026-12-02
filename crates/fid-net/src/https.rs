//! Bounded, fail-closed HTTPS egress transport over TLS 1.2+ (`rustls` + `ring`) and strict
//! HTTP/1.1 framing (`spec/core/bus/pol/egress/NODE.md` `REQ-007`, `REQ-008`, `REQ-009`,
//! `D-059` §1–§2).

use crate::connect_tcp;
use crate::pin::{resolve_pinned, HostPinPolicy};
use fid_bus::error::Untrusted;
use fid_bus::handler::CancelToken;
use fid_bus::policy::egress::{
    Destination, DestinationKind, HttpMethod, HttpsUrl, NetPermit, ResponseLimit, SendOutcome, Transport,
    MAX_RECEIPT_CHARS, MAX_RESPONSE_BYTES,
};
use fid_types::{Digest, SideEffect};
use rustls_pki_types::{CertificateDer, ServerName};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default total deadline across TCP connect + TLS handshake + request write + response read
/// (`D-059` §1.4; satisfies `ECO.REL.UPD` `REQ-002`/`REQ-009`/`AC-7`).
pub const DEFAULT_HTTPS_TOTAL_TIMEOUT: Duration = Duration::from_secs(15);
/// Default TCP connect timeout (bounded by `total_timeout`).
pub const DEFAULT_HTTPS_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Minimum configurable total HTTPS timeout (`D-059` §1.4).
pub const MIN_HTTPS_TIMEOUT: Duration = Duration::from_secs(1);
/// Maximum configurable total HTTPS timeout (`D-059` §1.4).
pub const MAX_HTTPS_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum blocking socket read/write slice timeout so `CancelToken` is observed promptly.
pub const MAX_IO_SLICE_TIMEOUT: Duration = Duration::from_millis(250);
/// Hard cap on total HTTP response status line + header bytes (`D-059` §2.2).
pub const MAX_RESPONSE_HEADER_BYTES: usize = 16_384;
/// Hard cap on HTTP response header count (`D-059` §2.2).
pub const MAX_RESPONSE_HEADERS: usize = 64;

const MAX_CHUNK_LINE_BYTES: usize = 1024;
const READ_CHUNK_SIZE: usize = 8192;

/// Trust root source for HTTPS server certificate verification (`D-059` §1.1).
#[derive(Debug, Clone, Default)]
pub enum TrustRoots {
    /// Load OS/platform trust roots via `rustls-native-certs`; fails closed if none load.
    #[default]
    System,
    /// Trust strictly and exclusively the supplied DER root certificates (for tests or
    /// enterprise private CAs; never merges system roots).
    Custom(Vec<CertificateDer<'static>>),
}

/// Configuration error returned by [`HttpsTransport::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpsConfigError(String);

impl HttpsConfigError {
    fn new(msg: impl Into<String>) -> Self {
        HttpsConfigError(msg.into())
    }
}

impl fmt::Display for HttpsConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid HTTPS transport configuration: {}", self.0)
    }
}

impl std::error::Error for HttpsConfigError {}

/// Validated configuration for [`HttpsTransport`].
#[derive(Debug, Clone)]
pub struct HttpsClientConfig {
    /// Total deadline across connect + TLS + request + response (`1..=60 s`, default `15 s`).
    pub total_timeout: Duration,
    /// TCP connect deadline (non-zero, `<= total_timeout`, default `10 s`).
    pub connect_timeout: Duration,
    /// ASCII `User-Agent` header value (no CR/LF/CTL).
    pub user_agent: String,
    /// SSRF/DNS-rebinding pin policy (default: `allow_loopback = false`).
    pub pin_policy: HostPinPolicy,
    /// Server certificate trust roots (default: [`TrustRoots::System`]).
    pub trust_roots: TrustRoots,
}

impl Default for HttpsClientConfig {
    fn default() -> Self {
        HttpsClientConfig {
            total_timeout: DEFAULT_HTTPS_TOTAL_TIMEOUT,
            connect_timeout: DEFAULT_HTTPS_CONNECT_TIMEOUT,
            user_agent: format!("metrologymaven/{}", env!("CARGO_PKG_VERSION")),
            pin_policy: HostPinPolicy::default(),
            trust_roots: TrustRoots::System,
        }
    }
}

/// Strict HTTPS egress transport (`Send + Sync + 'static`, `impl Transport`).
///
/// - Negotiates TLS 1.3 or TLS 1.2 (`rustls` + `ring`) with session resumption disabled.
/// - Verifies server certificate chain and hostname strictly against `url.host()` using
///   platform or explicitly configured trust roots (never disabling verification).
/// - Pins one resolved `(SocketAddr, ServerName)` under `&NetPermit` (`D-059` §1.3).
/// - Ignores proxy env vars, sends no cookies, reuses no connections, never retries, and
///   refuses all HTTP `3xx` redirects without reading `Location` (`D-059` §1.2).
/// - Bounds response headers (`16 KiB` / `64` headers) and response body (`limit + 1` fail
///   closed without pre-allocating untrusted `Content-Length`; `D-059` §2.2–§2.3).
pub struct HttpsTransport {
    config: HttpsClientConfig,
    tls: Arc<rustls::ClientConfig>,
}

impl fmt::Debug for HttpsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpsTransport").field("config", &self.config).finish_non_exhaustive()
    }
}

impl HttpsTransport {
    /// Builds and validates a new HTTPS transport. Fails closed on invalid timeouts, invalid
    /// `User-Agent`, or missing trust roots.
    pub fn new(config: HttpsClientConfig) -> Result<Self, HttpsConfigError> {
        if config.total_timeout < MIN_HTTPS_TIMEOUT || config.total_timeout > MAX_HTTPS_TIMEOUT {
            return Err(HttpsConfigError::new(format!(
                "total_timeout must be between {}s and {}s",
                MIN_HTTPS_TIMEOUT.as_secs(),
                MAX_HTTPS_TIMEOUT.as_secs()
            )));
        }
        if config.connect_timeout.is_zero() || config.connect_timeout > config.total_timeout {
            return Err(HttpsConfigError::new("connect_timeout must be non-zero and <= total_timeout"));
        }
        if config.user_agent.is_empty()
            || config.user_agent.len() > 256
            || !config.user_agent.bytes().all(|b| (0x20..=0x7e).contains(&b))
        {
            return Err(HttpsConfigError::new("user_agent must be 1..=256 printable ASCII bytes without CR/LF/CTL"));
        }

        let mut roots = rustls::RootCertStore::empty();
        match &config.trust_roots {
            TrustRoots::System => {
                let loaded = rustls_native_certs::load_native_certs();
                let (added, _ignored) = roots.add_parsable_certificates(loaded.certs);
                if added == 0 {
                    return Err(HttpsConfigError::new("no usable system TLS trust roots were loaded"));
                }
            }
            TrustRoots::Custom(certs) => {
                if certs.is_empty() {
                    return Err(HttpsConfigError::new("custom trust roots must not be empty"));
                }
                let (added, ignored) = roots.add_parsable_certificates(certs.iter().cloned());
                if ignored > 0 {
                    return Err(HttpsConfigError::new(format!(
                        "custom trust roots contained {ignored} malformed certificate(s)"
                    )));
                }
                if added == 0 {
                    return Err(HttpsConfigError::new("no valid custom TLS trust roots were provided"));
                }
            }
        }

        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .map_err(|e| HttpsConfigError::new(format!("TLS protocol configuration failed: {e}")))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.resumption = rustls::client::Resumption::disabled();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];

        Ok(HttpsTransport { config, tls: Arc::new(tls) })
    }

    /// Returns the validated configuration.
    pub fn config(&self) -> &HttpsClientConfig {
        &self.config
    }
}

// ------------------------------------------------------------------ deadline + cancel stream

/// Wraps a connected `TcpStream` so every blocking read/write runs in `<= 250 ms` slices under
/// an overall `Instant` deadline, polling `CancelToken` on every slice.
///
/// Cancellation returns `ErrorKind::ConnectionAborted` (never `Interrupted`, which `rustls` and
/// `std::io::{read_exact, write_all}` automatically retry) so aborted I/O unwinds immediately.
struct DeadlineStream<'a> {
    stream: TcpStream,
    deadline: Instant,
    cancel: &'a CancelToken,
    cancelled: bool,
    timed_out: bool,
}

impl<'a> DeadlineStream<'a> {
    fn new(stream: TcpStream, deadline: Instant, cancel: &'a CancelToken) -> Self {
        DeadlineStream { stream, deadline, cancel, cancelled: false, timed_out: false }
    }

    fn next_slice(&mut self) -> io::Result<Duration> {
        if self.cancel.is_cancelled() {
            self.cancelled = true;
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "cancelled"));
        }
        let rem = self.deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            self.timed_out = true;
            return Err(io::Error::new(io::ErrorKind::TimedOut, "HTTPS total timeout exceeded"));
        }
        Ok(rem.min(MAX_IO_SLICE_TIMEOUT))
    }

    fn close(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let slice = self.next_slice()?;
            self.stream.set_read_timeout(Some(slice))?;
            match self.stream.read(buf) {
                Ok(n) => return Ok(n),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if self.cancel.is_cancelled() {
                        self.cancelled = true;
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "cancelled"));
                    }
                    if Instant::now() >= self.deadline {
                        self.timed_out = true;
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "HTTPS total timeout exceeded"));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            let slice = self.next_slice()?;
            self.stream.set_write_timeout(Some(slice))?;
            match self.stream.write(buf) {
                Ok(n) => return Ok(n),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if self.cancel.is_cancelled() {
                        self.cancelled = true;
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "cancelled"));
                    }
                    if Instant::now() >= self.deadline {
                        self.timed_out = true;
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "HTTPS total timeout exceeded"));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        loop {
            let slice = self.next_slice()?;
            self.stream.set_write_timeout(Some(slice))?;
            match self.stream.flush() {
                Ok(()) => return Ok(()),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if self.cancel.is_cancelled() {
                        self.cancelled = true;
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "cancelled"));
                    }
                    if Instant::now() >= self.deadline {
                        self.timed_out = true;
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "HTTPS total timeout exceeded"));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

// ------------------------------------------------------------------ strict HTTP/1.1 framing

enum ExchangeError {
    Cancelled,
    Failed(String),
}

fn map_io_err(e: io::Error, cancelled: bool, timed_out: bool, cancel: &CancelToken, stage: &str) -> ExchangeError {
    if cancelled || cancel.is_cancelled() {
        return ExchangeError::Cancelled;
    }
    if timed_out || e.kind() == io::ErrorKind::TimedOut {
        return ExchangeError::Failed(format!("HTTPS {stage} timed out"));
    }
    ExchangeError::Failed(format!("HTTPS {stage} failed: {e}"))
}

fn is_url_token_safe(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
        )
}

fn is_valid_field_value_byte(b: u8) -> bool {
    b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0x80
}

fn trim_ows(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|&b| b != b' ' && b != b'\t').unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|&b| b != b' ' && b != b'\t').map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn find_crlfcrlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

struct ParsedHeaders {
    status: u16,
    content_length: Option<u64>,
    chunked: bool,
    etag: Option<String>,
}

fn parse_status_line(line: &[u8]) -> Result<u16, String> {
    let rest = if let Some(r) = line.strip_prefix(b"HTTP/1.1 ") {
        r
    } else if let Some(r) = line.strip_prefix(b"HTTP/1.0 ") {
        r
    } else {
        return Err("malformed HTTP status line: unsupported version".into());
    };
    if rest.len() < 3 {
        return Err("malformed HTTP status line: missing status code".into());
    }
    let code_bytes = &rest[..3];
    if !code_bytes.iter().all(u8::is_ascii_digit) {
        return Err("malformed HTTP status line: non-digit status code".into());
    }
    let status =
        u16::from(code_bytes[0] - b'0') * 100 + u16::from(code_bytes[1] - b'0') * 10 + u16::from(code_bytes[2] - b'0');
    if !(100..=599).contains(&status) {
        return Err("malformed HTTP status line: status code out of range".into());
    }
    let tail = &rest[3..];
    if !tail.is_empty() {
        if tail[0] != b' ' {
            return Err("malformed HTTP status line: expected space after status code".into());
        }
        if !tail[1..].iter().all(|&b| b == b'\t' || (0x20..=0x7e).contains(&b)) {
            return Err("malformed HTTP status line: invalid character in reason phrase".into());
        }
    }
    Ok(status)
}

fn validate_no_nul_or_bare_cr_lf(block: &[u8]) -> Result<(), String> {
    let mut i = 0;
    while i < block.len() {
        let b = block[i];
        if b == 0x00 {
            return Err("NUL byte in HTTP response headers refused".into());
        }
        if b == b'\r' {
            if i + 1 >= block.len() || block[i + 1] != b'\n' {
                return Err("bare CR in HTTP response headers refused".into());
            }
            i += 2;
            continue;
        }
        if b == b'\n' {
            return Err("bare LF in HTTP response headers refused".into());
        }
        i += 1;
    }
    Ok(())
}

fn split_crlf_lines(block: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + 1 < block.len() {
        if block[i] == b'\r' && block[i + 1] == b'\n' {
            lines.push(&block[start..i]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push(&block[start..]);
    lines
}

fn parse_response_headers(header_block: &[u8]) -> Result<ParsedHeaders, String> {
    validate_no_nul_or_bare_cr_lf(header_block)?;
    let lines = split_crlf_lines(header_block);
    let Some((&status_line, header_lines)) = lines.split_first() else {
        return Err("empty HTTP response header block".into());
    };
    let status = parse_status_line(status_line)?;

    // D-059 §1.2: 3xx redirects are immediately refused without reading Location; any non-2xx
    // immediately fails without retrying.
    if (300..=399).contains(&status) {
        return Err(format!("HTTPS redirect ({status}) refused"));
    }
    if !(200..=299).contains(&status) {
        return Err(format!("HTTPS server returned non-2xx status {status}"));
    }

    if header_lines.len() > MAX_RESPONSE_HEADERS {
        return Err(format!("HTTP response exceeded {MAX_RESPONSE_HEADERS} headers"));
    }

    let mut content_length: Option<u64> = None;
    let mut saw_transfer_encoding = false;
    let mut chunked = false;
    let mut etag: Option<String> = None;

    for &line in header_lines {
        if line.is_empty() {
            return Err("unexpected empty header line".into());
        }
        if line[0] == b' ' || line[0] == b'\t' {
            return Err("obs-fold header continuation refused".into());
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            return Err("malformed HTTP header line without colon".into());
        };
        let name = &line[..colon];
        let raw_val = &line[colon + 1..];
        if name.is_empty() || !name.iter().all(|&b| is_tchar(b)) {
            return Err("invalid HTTP header name".into());
        }
        if !raw_val.iter().all(|&b| is_valid_field_value_byte(b)) {
            return Err("invalid control character in HTTP header value".into());
        }
        let val = trim_ows(raw_val);

        if name.eq_ignore_ascii_case(b"content-length") {
            if val.is_empty() || !val.iter().all(u8::is_ascii_digit) {
                return Err("malformed Content-Length header".into());
            }
            let val_str = std::str::from_utf8(val).map_err(|_| "non-UTF8 Content-Length".to_string())?;
            let parsed = val_str.parse::<u64>().map_err(|_| "Content-Length integer overflow".to_string())?;
            if let Some(prev) = content_length {
                if prev != parsed {
                    return Err("conflicting duplicate Content-Length headers".into());
                }
            } else {
                content_length = Some(parsed);
            }
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            saw_transfer_encoding = true;
            if val.eq_ignore_ascii_case(b"chunked") && !chunked {
                chunked = true;
            } else {
                return Err("unsupported or duplicate Transfer-Encoding header".into());
            }
        } else if name.eq_ignore_ascii_case(b"etag") && etag.is_none() {
            if let Ok(s) = std::str::from_utf8(val) {
                if !s.is_empty() {
                    etag = Some(s.to_string());
                }
            }
        }
    }

    if saw_transfer_encoding && content_length.is_some() {
        return Err("conflicting Transfer-Encoding and Content-Length headers".into());
    }

    Ok(ParsedHeaders { status, content_length, chunked, etag })
}

struct PrefixedReader<R> {
    prefix: Vec<u8>,
    pos: usize,
    inner: R,
}

impl<R: Read> PrefixedReader<R> {
    fn new(prefix: Vec<u8>, inner: R) -> Self {
        PrefixedReader { prefix, pos: 0, inner }
    }

    fn read_byte(&mut self) -> io::Result<Option<u8>> {
        let mut b = [0u8; 1];
        loop {
            match self.read(&mut b) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(b[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn read_crlf_line(&mut self, max_bytes: usize) -> Result<Vec<u8>, io::Error> {
        let mut line = Vec::new();
        loop {
            let Some(b) = self.read_byte()? else {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected EOF while reading CRLF line"));
            };
            if b == 0x00 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "NUL byte in chunk framing"));
            }
            if b == b'\n' {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "bare LF in chunk framing"));
            }
            if b == b'\r' {
                let Some(next) = self.read_byte()? else {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected EOF after CR"));
                };
                if next != b'\n' {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "bare CR in chunk framing"));
                }
                return Ok(line);
            }
            if line.len() >= max_bytes {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "chunk framing line exceeded cap"));
            }
            line.push(b);
        }
    }
}

impl<R: Read> Read for PrefixedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.prefix.len() {
            let avail = &self.prefix[self.pos..];
            let n = buf.len().min(avail.len());
            buf[..n].copy_from_slice(&avail[..n]);
            self.pos += n;
            return Ok(n);
        }
        self.inner.read(buf)
    }
}

fn trim_trailing_ows(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().rposition(|&b| b != b' ' && b != b'\t').map_or(0, |i| i + 1);
    &bytes[..end]
}

fn parse_chunk_size_line(line: &[u8]) -> Result<u64, String> {
    if line.is_empty() {
        return Err("empty chunk-size line".into());
    }
    let (size_part, ext_part) = match line.iter().position(|&b| b == b';') {
        Some(idx) => (&line[..idx], Some(&line[idx + 1..])),
        None => (line, None),
    };
    if let Some(ext) = ext_part {
        if !ext.iter().all(|&b| is_valid_field_value_byte(b)) {
            return Err("invalid control character in chunk extension".into());
        }
    }
    // RFC 9112 §7.1.1: reject leading OWS; permit optional trailing BWS only before `;` chunk-ext.
    let trimmed = if ext_part.is_some() { trim_trailing_ows(size_part) } else { size_part };
    if trimmed.is_empty() || trimmed.len() > 16 || !trimmed.iter().all(u8::is_ascii_hexdigit) {
        return Err("malformed chunk size".into());
    }
    let hex = std::str::from_utf8(trimmed).map_err(|_| "non-UTF8 chunk size".to_string())?;
    u64::from_str_radix(hex, 16).map_err(|_| "chunk size overflow".to_string())
}

fn read_exact_bounded<R: Read>(reader: &mut R, out: &mut Vec<u8>, mut remaining: usize) -> io::Result<()> {
    let mut scratch = [0u8; READ_CHUNK_SIZE];
    while remaining > 0 {
        let want = remaining.min(scratch.len());
        match reader.read(&mut scratch[..want]) {
            Ok(0) => {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HTTP response body"));
            }
            Ok(n) => {
                out.extend_from_slice(&scratch[..n]);
                remaining -= n;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read_chunked_body<R: Read>(reader: &mut PrefixedReader<R>, limit: usize) -> Result<Vec<u8>, io::Error> {
    let mut body = Vec::new();
    loop {
        let size_line = reader.read_crlf_line(MAX_CHUNK_LINE_BYTES)?;
        let chunk_size =
            parse_chunk_size_line(&size_line).map_err(|why| io::Error::new(io::ErrorKind::InvalidData, why))?;
        if chunk_size == 0 {
            // Bounded trailer section until empty CRLF line.
            let mut trailer_bytes: usize = 0;
            let mut trailer_count: usize = 0;
            loop {
                let remaining_trailer_budget = MAX_RESPONSE_HEADER_BYTES.saturating_sub(trailer_bytes);
                let line = reader.read_crlf_line(remaining_trailer_budget)?;
                if line.is_empty() {
                    break;
                }
                trailer_count += 1;
                trailer_bytes = trailer_bytes.saturating_add(line.len().saturating_add(2));
                if trailer_count > MAX_RESPONSE_HEADERS || trailer_bytes > MAX_RESPONSE_HEADER_BYTES {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "chunked trailers exceeded header cap"));
                }
                if line[0] == b' ' || line[0] == b'\t' {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "obs-fold in chunked trailer refused"));
                }
                let Some(colon) = line.iter().position(|&b| b == b':') else {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "malformed chunked trailer"));
                };
                if colon == 0
                    || !line[..colon].iter().all(|&b| is_tchar(b))
                    || !line[colon + 1..].iter().all(|&b| is_valid_field_value_byte(b))
                {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid chunked trailer header"));
                }
            }
            return Ok(body);
        }
        let allowed_remaining = limit.saturating_sub(body.len()) as u64;
        if chunk_size > allowed_remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("response body exceeded limit of {limit} bytes"),
            ));
        }
        read_exact_bounded(reader, &mut body, chunk_size as usize)?;
        let end_line = reader.read_crlf_line(0)?;
        if !end_line.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "missing CRLF after chunk payload"));
        }
    }
}

fn read_close_delimited_body<R: Read>(reader: &mut PrefixedReader<R>, limit: usize) -> Result<Vec<u8>, io::Error> {
    let mut body = Vec::new();
    let mut scratch = [0u8; READ_CHUNK_SIZE];
    loop {
        let cap_left = limit.saturating_add(1).saturating_sub(body.len());
        if cap_left == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("response body exceeded limit of {limit} bytes"),
            ));
        }
        let want = cap_left.min(scratch.len());
        match reader.read(&mut scratch[..want]) {
            Ok(0) => return Ok(body),
            Ok(n) => {
                if body.len().saturating_add(n) > limit {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("response body exceeded limit of {limit} bytes"),
                    ));
                }
                body.extend_from_slice(&scratch[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn format_request_headers(url: &HttpsUrl, method: HttpMethod, user_agent: &str, body_len: usize) -> Vec<u8> {
    let host_header = if url.port() == 443 { url.host().to_string() } else { format!("{}:{}", url.host(), url.port()) };
    let mut req = String::with_capacity(256);
    req.push_str(method.as_str());
    req.push(' ');
    req.push_str(url.path());
    req.push_str(" HTTP/1.1\r\nHost: ");
    req.push_str(&host_header);
    req.push_str("\r\nUser-Agent: ");
    req.push_str(user_agent);
    req.push_str("\r\nConnection: close\r\n");
    match method {
        HttpMethod::Put | HttpMethod::Post => {
            req.push_str("Content-Type: application/octet-stream\r\nContent-Length: ");
            req.push_str(&body_len.to_string());
            req.push_str("\r\n");
        }
        HttpMethod::Get => {}
    }
    req.push_str("\r\n");
    req.into_bytes()
}

struct ExchangeOutput {
    receipt: Option<Untrusted<String>>,
    response_body: Option<Untrusted<Vec<u8>>>,
}

impl HttpsTransport {
    fn execute_exchange(
        &self,
        permit: &NetPermit<'_>,
        url: &HttpsUrl,
        method: HttpMethod,
        bytes: &[u8],
        response_limit: ResponseLimit,
        cancel: &CancelToken,
    ) -> Result<ExchangeOutput, ExchangeError> {
        if cancel.is_cancelled() {
            return Err(ExchangeError::Cancelled);
        }
        let deadline = Instant::now() + self.config.total_timeout;
        let pinned_addr = resolve_pinned(permit, url, self.config.pin_policy)
            .map_err(|e| ExchangeError::Failed(format!("HTTPS host pinning failed: {e}")))?;
        if cancel.is_cancelled() {
            return Err(ExchangeError::Cancelled);
        }

        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(ExchangeError::Failed("HTTPS total timeout exceeded before connect".into()));
        }
        let connect_budget = self.config.connect_timeout.min(rem);
        let tcp = connect_tcp(permit, &pinned_addr, connect_budget)
            .map_err(|e| map_io_err(e, false, false, cancel, "connect"))?;
        let _ = tcp.set_nodelay(true);
        if cancel.is_cancelled() {
            let _ = tcp.shutdown(Shutdown::Both);
            return Err(ExchangeError::Cancelled);
        }

        let server_name = ServerName::try_from(url.host().to_owned())
            .map_err(|_| ExchangeError::Failed("configured HTTPS host is not a valid TLS ServerName".into()))?;
        let mut tls_conn = rustls::ClientConnection::new(Arc::clone(&self.tls), server_name)
            .map_err(|e| ExchangeError::Failed(format!("TLS client setup failed: {e}")))?;

        let mut deadline_sock = DeadlineStream::new(tcp, deadline, cancel);

        // Complete TLS handshake under bounded I/O slices + total deadline.
        while tls_conn.is_handshaking() {
            if let Err(e) = tls_conn.complete_io(&mut deadline_sock) {
                let cancelled = deadline_sock.cancelled;
                let timed_out = deadline_sock.timed_out;
                deadline_sock.close();
                return Err(map_io_err(e, cancelled, timed_out, cancel, "TLS handshake"));
            }
        }

        let req_headers = format_request_headers(url, method, &self.config.user_agent, bytes.len());
        {
            let mut tls_stream = rustls::Stream::new(&mut tls_conn, &mut deadline_sock);
            if let Err(e) = tls_stream.write_all(&req_headers) {
                let cancelled = tls_stream.sock.cancelled;
                let timed_out = tls_stream.sock.timed_out;
                tls_stream.sock.close();
                return Err(map_io_err(e, cancelled, timed_out, cancel, "request header write"));
            }
            if !bytes.is_empty() {
                if let Err(e) = tls_stream.write_all(bytes) {
                    let cancelled = tls_stream.sock.cancelled;
                    let timed_out = tls_stream.sock.timed_out;
                    tls_stream.sock.close();
                    return Err(map_io_err(e, cancelled, timed_out, cancel, "request body write"));
                }
            }
            if let Err(e) = tls_stream.flush() {
                let cancelled = tls_stream.sock.cancelled;
                let timed_out = tls_stream.sock.timed_out;
                tls_stream.sock.close();
                return Err(map_io_err(e, cancelled, timed_out, cancel, "request flush"));
            }
        }

        // Read bounded response headers (<= MAX_RESPONSE_HEADER_BYTES = 16 KiB).
        let mut raw_head = Vec::new();
        let mut scratch = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = find_crlfcrlf(&raw_head) {
                break pos;
            }
            let remaining_head_room = MAX_RESPONSE_HEADER_BYTES.saturating_sub(raw_head.len());
            if remaining_head_room == 0 {
                deadline_sock.close();
                return Err(ExchangeError::Failed(format!(
                    "HTTP response headers exceeded {MAX_RESPONSE_HEADER_BYTES} bytes"
                )));
            }
            let want = remaining_head_room.min(scratch.len());
            let mut tls_stream = rustls::Stream::new(&mut tls_conn, &mut deadline_sock);
            match tls_stream.read(&mut scratch[..want]) {
                Ok(0) => {
                    tls_stream.sock.close();
                    return Err(ExchangeError::Failed("unexpected EOF while reading HTTP response headers".into()));
                }
                Ok(n) => {
                    raw_head.extend_from_slice(&scratch[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let cancelled = tls_stream.sock.cancelled;
                    let timed_out = tls_stream.sock.timed_out;
                    tls_stream.sock.close();
                    return Err(map_io_err(e, cancelled, timed_out, cancel, "response header read"));
                }
            }
        };

        let header_block = &raw_head[..header_end];
        let parsed = match parse_response_headers(header_block) {
            Ok(p) => p,
            Err(why) => {
                deadline_sock.close();
                return Err(ExchangeError::Failed(why));
            }
        };

        let limit = response_limit.bytes().min(MAX_RESPONSE_BYTES);
        let body_prefix = raw_head[header_end + 4..].to_vec();

        if parsed.status == 204 || parsed.status == 205 {
            if parsed.content_length.is_some_and(|n| n > 0) || parsed.chunked || !body_prefix.is_empty() {
                deadline_sock.close();
                return Err(ExchangeError::Failed(format!("HTTP {} response must not carry a body", parsed.status)));
            }
            deadline_sock.close();
            let receipt = parsed.etag.map(|etag| Untrusted::new(etag.chars().take(MAX_RECEIPT_CHARS).collect()));
            return Ok(ExchangeOutput { receipt, response_body: None });
        }

        let body_result: io::Result<Vec<u8>> = {
            let tls_stream = rustls::Stream::new(&mut tls_conn, &mut deadline_sock);
            let mut reader = PrefixedReader::new(body_prefix, tls_stream);
            if parsed.chunked {
                read_chunked_body(&mut reader, limit)
            } else if let Some(cl) = parsed.content_length {
                if cl > limit as u64 {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("response body Content-Length ({cl}) exceeded limit of {limit} bytes"),
                    ))
                } else {
                    let mut out = Vec::new();
                    read_exact_bounded(&mut reader, &mut out, cl as usize).map(|()| out)
                }
            } else {
                read_close_delimited_body(&mut reader, limit)
            }
        };

        let body = match body_result {
            Ok(b) => {
                deadline_sock.close();
                b
            }
            Err(e) => {
                let cancelled = deadline_sock.cancelled;
                let timed_out = deadline_sock.timed_out;
                deadline_sock.close();
                return Err(map_io_err(e, cancelled, timed_out, cancel, "response body read"));
            }
        };

        if body.len() > limit {
            return Err(ExchangeError::Failed(format!("response body exceeded limit of {limit} bytes")));
        }

        // D-059 §2.4 / REQ-009: remote_receipt comes ONLY from an explicit UTF-8 ETag header
        // (capped at MAX_RECEIPT_CHARS); raw response body bytes MUST NEVER enter receipt or the
        // EgressSend Record Journal event.
        let receipt = parsed.etag.map(|etag| Untrusted::new(etag.chars().take(MAX_RECEIPT_CHARS).collect()));

        let response_body =
            if method == HttpMethod::Get || !body.is_empty() { Some(Untrusted::new(body)) } else { None };

        Ok(ExchangeOutput { receipt, response_body })
    }
}

impl Transport for HttpsTransport {
    fn send(
        &self,
        permit: &NetPermit<'_>,
        destination: &Destination,
        _artifact: &Digest,
        bytes: &[u8],
        response_limit: ResponseLimit,
        cancel: &CancelToken,
    ) -> SendOutcome {
        let failed = |why: String| SendOutcome::Failed { reason: Untrusted::new(why) };
        if permit.class() != SideEffect::X1 {
            return failed("HTTPS egress transport requires an X1 permit".into());
        }
        let DestinationKind::Https { url, method } = destination.kind() else {
            return failed("not an https destination".into());
        };
        if *method == HttpMethod::Get && !bytes.is_empty() {
            return failed("GET destination requires an empty artifact".into());
        }
        if !is_url_token_safe(url.host()) || !is_url_token_safe(url.path()) {
            return failed("configured HTTPS URL host or path contains forbidden bytes".into());
        }
        match self.execute_exchange(permit, url, *method, bytes, response_limit, cancel) {
            Ok(ExchangeOutput { receipt, response_body }) => SendOutcome::Sent { receipt, response_body },
            Err(ExchangeError::Cancelled) => SendOutcome::Cancelled,
            Err(ExchangeError::Failed(why)) => failed(why),
        }
    }
}
