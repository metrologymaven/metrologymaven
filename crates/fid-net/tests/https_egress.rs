//! End-to-end HTTPS egress, TLS verification, SSRF/DNS-rebinding pinning, bounded responses,
//! and R0 driver-host handshake tests (`spec/core/bus/pol/egress/NODE.md` AC-1, AC-6, AC-7,
//! AC-8, AC-9; `D-059`).
//!
//! Uses an ephemeral in-process 2-cert Ed25519 X.509 v3 DER chain minted via `ring` and a local
//! loopback `rustls::ServerConnection`. Zero traffic ever leaves `127.0.0.1` / `localhost`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Code};
use fid_bus::handler::{CancelSource, CancelToken, HandlerCtx};
use fid_bus::policy::egress::{
    authorise, command_defs, issue_handshake_permit_for_tests, issue_permit_for_tests, ApprovalDialog, Destinations,
    EgressApproval, EgressDecision, EgressPrompt, EgressSender, HostEndpoint, HostIp, HttpsUrl, Outcome, PermitScope,
    ResponseLimit, SendOutcome, Transport, Transports, EMPTY_ARTIFACT_DIGEST, MAX_HANDSHAKE_READ_BYTES,
    MAX_HANDSHAKE_WRITE_BYTES, MAX_RECEIPT_CHARS, MAX_RESPONSE_B64_CHARS, MAX_RESPONSE_BYTES,
};
use fid_bus::policy::projection::RequestBook;
use fid_bus::principal::{
    Channel, ChannelKind, ConfirmMethod, Identity, OsUser, PresenceOutcome, PrincipalId, SessionId, SessionKey,
    SessionTable, UpgradeClock,
};
use fid_bus::validate::{resolve, validate_params, CommandTable};
use fid_canon::{parse, to_canonical_bytes, CValue, Digest as CanonDigest};
use fid_journal::EntryTime;
use fid_net::{
    connect_host_handshake, resolve_pinned, validate_and_pin_addrs, HostPinPolicy, HttpsClientConfig, HttpsTransport,
    TrustRoots, MAX_HTTPS_TIMEOUT, MAX_RESPONSE_HEADERS, MAX_RESPONSE_HEADER_BYTES, MIN_HTTPS_TIMEOUT,
};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
use fid_store::cas::{BlobStore, PutOpts};
use fid_types::Digest;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustls::ServerConnection;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ ephemeral 2-cert Ed25519 X.509 v3 DER builder

fn der_len(len: usize) -> Vec<u8> {
    if len < 0x80 {
        vec![len as u8]
    } else if len <= 0xff {
        vec![0x81, len as u8]
    } else {
        vec![0x82, (len >> 8) as u8, (len & 0xff) as u8]
    }
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 3 + body.len());
    out.push(tag);
    out.extend_from_slice(&der_len(body.len()));
    out.extend_from_slice(body);
    out
}

fn der_seq(items: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = items.iter().flat_map(|v| v.iter().copied()).collect();
    der_tlv(0x30, &body)
}

fn der_set(items: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = items.iter().flat_map(|v| v.iter().copied()).collect();
    der_tlv(0x31, &body)
}

fn der_oid(encoded: &[u8]) -> Vec<u8> {
    der_tlv(0x06, encoded)
}

fn der_bit_string(unused_bits: u8, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(1 + bytes.len());
    body.push(unused_bits);
    body.extend_from_slice(bytes);
    der_tlv(0x03, &body)
}

fn der_alg_ed25519() -> Vec<u8> {
    // RFC 8410 §3: OID 1.3.101.112 with absent parameters.
    der_seq(&[der_oid(&[0x2b, 0x65, 0x70])])
}

fn der_name_cn(cn: &str) -> Vec<u8> {
    let atv = der_seq(&[der_oid(&[0x55, 0x04, 0x03]), der_tlv(0x0c, cn.as_bytes())]);
    der_seq(&[der_set(&[atv])])
}

fn der_validity() -> Vec<u8> {
    // Valid 2025-01-01 to 2035-01-01 UTC.
    der_seq(&[der_tlv(0x17, b"250101000000Z"), der_tlv(0x17, b"350101000000Z")])
}

fn der_spki(pubkey: &[u8]) -> Vec<u8> {
    der_seq(&[der_alg_ed25519(), der_bit_string(0, pubkey)])
}

fn der_ext(oid: &[u8], critical: bool, value: &[u8]) -> Vec<u8> {
    let mut fields = vec![der_oid(oid)];
    if critical {
        fields.push(der_tlv(0x01, &[0xff]));
    }
    fields.push(der_tlv(0x04, value));
    der_seq(&fields)
}

fn sign_x509_v3(
    serial: u8,
    issuer_cn: &str,
    subject_cn: &str,
    subject_pubkey: &[u8],
    extensions: &[Vec<u8>],
    signer: &Ed25519KeyPair,
) -> CertificateDer<'static> {
    let version = der_tlv(0xa0, &der_tlv(0x02, &[2]));
    let serial_der = der_tlv(0x02, &[serial]);
    let exts_wrap = der_tlv(0xa3, &der_seq(extensions));
    let tbs = der_seq(&[
        version,
        serial_der,
        der_alg_ed25519(),
        der_name_cn(issuer_cn),
        der_validity(),
        der_name_cn(subject_cn),
        der_spki(subject_pubkey),
        exts_wrap,
    ]);
    let sig = signer.sign(&tbs);
    let cert = der_seq(&[tbs, der_alg_ed25519(), der_bit_string(0, sig.as_ref())]);
    CertificateDer::from(cert)
}

struct TestPki {
    ca_cert: CertificateDer<'static>,
    leaf_cert: CertificateDer<'static>,
    leaf_key_pkcs8: Vec<u8>,
}

impl TestPki {
    fn mint(ca_cn: &str, dns_sans: &[&str], ip_sans: &[[u8; 4]]) -> Self {
        let rng = SystemRandom::new();
        let ca_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ca_key = Ed25519KeyPair::from_pkcs8(ca_pkcs8.as_ref()).unwrap();

        let ca_bc = der_ext(&[0x55, 0x1d, 0x13], true, &der_seq(&[der_tlv(0x01, &[0xff])]));
        // KeyUsage: keyCertSign (bit 5 = 0x04) + cRLSign (bit 6 = 0x02).
        let ca_ku = der_ext(&[0x55, 0x1d, 0x0f], true, &der_bit_string(1, &[0x06]));
        let ca_cert = sign_x509_v3(1, ca_cn, ca_cn, ca_key.public_key().as_ref(), &[ca_bc, ca_ku], &ca_key);

        let leaf_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let leaf_key = Ed25519KeyPair::from_pkcs8(leaf_pkcs8.as_ref()).unwrap();

        let leaf_bc = der_ext(&[0x55, 0x1d, 0x13], true, &der_seq(&[]));
        // KeyUsage: digitalSignature (bit 0 = 0x80).
        let leaf_ku = der_ext(&[0x55, 0x1d, 0x0f], true, &der_bit_string(7, &[0x80]));
        // EKU: id-kp-serverAuth (1.3.6.1.5.5.7.3.1).
        let leaf_eku = der_ext(
            &[0x55, 0x1d, 0x25],
            false,
            &der_seq(&[der_oid(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01])]),
        );
        let mut san_entries = Vec::new();
        for dns in dns_sans {
            san_entries.push(der_tlv(0x82, dns.as_bytes()));
        }
        for ip in ip_sans {
            san_entries.push(der_tlv(0x87, ip));
        }
        let leaf_san = der_ext(&[0x55, 0x1d, 0x11], false, &der_seq(&san_entries));
        let leaf_cn = dns_sans.first().copied().unwrap_or("localhost");
        let leaf_cert = sign_x509_v3(
            2,
            ca_cn,
            leaf_cn,
            leaf_key.public_key().as_ref(),
            &[leaf_bc, leaf_ku, leaf_eku, leaf_san],
            &ca_key,
        );

        TestPki { ca_cert, leaf_cert, leaf_key_pkcs8: leaf_pkcs8.as_ref().to_vec() }
    }

    fn server_config(&self) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key_pkcs8.clone()));
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![self.leaf_cert.clone()], key)
            .unwrap();
        Arc::new(cfg)
    }
}

// ------------------------------------------------------------------ local HTTPS test server

#[derive(Debug, Clone)]
struct RecordedRequest {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

enum ServerBehavior {
    RawResponse(Vec<u8>),
    StallAfterHeaders(Duration),
    StallBeforeResponse(Duration),
}

struct LocalHttpsServer {
    port: u16,
    connections: Arc<AtomicUsize>,
    requests: Arc<std::sync::Mutex<Vec<RecordedRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LocalHttpsServer {
    fn spawn(
        pki: &TestPki,
        max_conns: usize,
        behavior: impl Fn(&RecordedRequest) -> ServerBehavior + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_cfg = pki.server_config();
        let connections = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let conns_clone = Arc::clone(&connections);
        let reqs_clone = Arc::clone(&requests);

        let handle = thread::spawn(move || {
            for _ in 0..max_conns {
                let Ok((mut tcp, _)) = listener.accept() else { break };
                conns_clone.fetch_add(1, Ordering::SeqCst);
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
                let mut conn = ServerConnection::new(Arc::clone(&server_cfg)).unwrap();
                while conn.is_handshaking() {
                    if conn.complete_io(&mut tcp).is_err() {
                        break;
                    }
                }
                if conn.is_handshaking() {
                    continue;
                }
                let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
                let Some(req) = read_http_request(&mut tls) else {
                    continue;
                };
                reqs_clone.lock().unwrap().push(req.clone());
                match behavior(&req) {
                    ServerBehavior::RawResponse(raw) => {
                        let _ = tls.write_all(&raw);
                        let _ = tls.flush();
                        tls.conn.send_close_notify();
                        let _ = tls.conn.complete_io(tls.sock);
                    }
                    ServerBehavior::StallBeforeResponse(dur) => {
                        thread::sleep(dur);
                    }
                    ServerBehavior::StallAfterHeaders(dur) => {
                        let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial");
                        let _ = tls.flush();
                        thread::sleep(dur);
                    }
                }
            }
        });

        LocalHttpsServer { port, connections, requests, handle: Some(handle) }
    }

    fn count(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    fn take_requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn join(mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn read_http_request<R: Read>(r: &mut R) -> Option<RecordedRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = r.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?.to_string();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let val = v.trim().to_string();
            if k.eq_ignore_ascii_case("content-length") {
                content_len = val.parse().unwrap_or(0);
            }
            headers.push((k.trim().to_string(), val));
        }
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < content_len {
        let want = (content_len - body.len()).min(tmp.len());
        let n = r.read(&mut tmp[..want]).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);
    Some(RecordedRequest { request_line, headers, body })
}

// ------------------------------------------------------------------ bus test harness

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "fid-net-https-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TestChannel {
    identity: Identity,
    session: SessionKey,
}

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Gui
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

struct ConfirmDialog(OsUser);

impl ApprovalDialog for ConfirmDialog {
    fn confirm(&self, _prompt: &EgressPrompt, _deadline: Duration) -> PresenceOutcome {
        PresenceOutcome::Confirmed { os_user: self.0.clone(), method: ConfirmMethod::GuiPrompt }
    }
}

struct FixedClock;

impl UpgradeClock for FixedClock {
    fn now(&mut self) -> EntryTime {
        EntryTime { utc: "2026-12-02T12:00:00Z".into(), mono_ns: 1_000, sync: "ntp".into() }
    }
}

fn egress_def() -> CommandDef {
    command_defs().unwrap().into_iter().next().unwrap()
}

fn fixture_artifact() -> (Vec<u8>, Digest) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes = std::fs::read(root.join("fixtures/core/bus/pol/egress/artifact.bin")).unwrap();
    let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
    (bytes, digest)
}

fn make_https_dest(id: &str, url: &str, method: &str) -> Destinations {
    let mut item = BTreeMap::new();
    item.insert("id".into(), CValue::Str(id.into()));
    item.insert("kind".into(), CValue::Str("https".into()));
    item.insert("url".into(), CValue::Str(url.into()));
    item.insert("method".into(), CValue::Str(method.into()));
    Destinations::from_value(&CValue::Arr(vec![CValue::Obj(item)])).unwrap()
}

fn test_transport(ca: CertificateDer<'static>, timeout: Duration) -> HttpsTransport {
    HttpsTransport::new(HttpsClientConfig {
        total_timeout: timeout,
        connect_timeout: timeout,
        pin_policy: HostPinPolicy { allow_loopback: true },
        trust_roots: TrustRoots::Custom(vec![ca]),
        ..HttpsClientConfig::default()
    })
    .unwrap()
}

fn run_egress(
    store: &BlobStore,
    destinations: &Destinations,
    dest_id: &str,
    artifact: Digest,
    max_response_bytes: Option<usize>,
    transport: &HttpsTransport,
    cancel: CancelToken,
) -> Result<fid_bus::policy::egress::Sent, BusError> {
    let mut table = SessionTable::new();
    let mut identity = Identity::new(PrincipalId::new("alice").unwrap());
    let os_user = OsUser::new("alice").unwrap();
    identity.os_user = Some(os_user.clone());
    let session = table.open_session(SessionId::new("gui-alice").unwrap()).unwrap();
    let ch = TestChannel { identity, session };

    let dest = destinations.lookup(dest_id).unwrap();
    let approval = EgressApproval::ask(&table, &ch, &ConfirmDialog(os_user), &mut FixedClock, artifact, dest).unwrap();

    let mut p = BTreeMap::new();
    p.insert("artifact".into(), CValue::Str(artifact.as_str().into()));
    p.insert("destination".into(), CValue::Str(dest_id.into()));
    if let Some(lim) = max_response_bytes {
        p.insert("max_response_bytes".into(), CValue::Num(lim as f64));
    }
    let book = RequestBook::new();
    let view = book.view(CanonDigest([0x77; 32]));
    let now = EntryTime { utc: "2026-12-02T12:00:30Z".into(), mono_ns: 30_000_001_000, sync: "ntp".into() };
    let def = egress_def();
    let cmd_table = CommandTable::build(
        CanonDigest([0x11; 32]),
        vec![def.clone()],
        Catalogue::geo_frame().unwrap(),
        &ContextTypes::new(),
    )
    .unwrap();
    let principal = table.derive_principal(&ch).unwrap();
    let resolved = resolve(&cmd_table, "egress.send", 1, &principal).unwrap();
    let validated = validate_params(&resolved, &CValue::Obj(p), &view)?;
    let (_, decision) =
        authorise(&table, &ch, &def, validated.params(), fid_bus::Ask::Run, Some(approval), destinations, &view, &now)?;
    let EgressDecision::Send(cleared) = decision else { panic!("expected Send") };

    let mut scope = PermitScope::new();
    let permit = issue_permit_for_tests(&def, &mut scope).unwrap();
    let ctx = HandlerCtx::derive(&table, &ch, 0, cancel).unwrap();
    let sender = EgressSender::new(store, Transports { network_root: None, https: Some(transport) });
    sender.send(*cleared, destinations, &permit, &ctx)
}

fn event_obj(sent: &fid_bus::policy::egress::Sent) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = sent.events[0].body() else { panic!("event body not object") };
    o
}

// ------------------------------------------------------------------ AC-1: real HTTPS PUT & POST

#[test]
fn ac1_real_https_put_and_post_over_loopback_127_and_localhost() {
    let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
    let (bytes, digest) = fixture_artifact();
    let dir = TempDir::new("ac1");
    let store = BlobStore::open(&dir.0).unwrap();
    let stored = store.put_bytes(&bytes, PutOpts::default()).unwrap();
    assert_eq!(stored.digest(), digest);

    let server = LocalHttpsServer::spawn(&pki, 3, |_req| {
        ServerBehavior::RawResponse(
            b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nETag: \"sha-ok-42\"\r\nConnection: close\r\n\r\nstored as 42"
                .to_vec(),
        )
    });
    let transport = test_transport(pki.ca_cert.clone(), Duration::from_secs(5));

    // 1. PUT to literal 127.0.0.1 (skips DNS)
    let dest_put_ip = make_https_dest("upload", &format!("https://127.0.0.1:{}/inbox", server.port), "PUT");
    let sent = run_egress(&store, &dest_put_ip, "upload", digest, None, &transport, CancelToken::never()).unwrap();
    assert_eq!(sent.outcome, Outcome::Sent);
    let ev = event_obj(&sent);
    assert_eq!(ev.get("artifact"), Some(&CValue::Str(digest.as_str().into())));
    assert_eq!(ev.get("bytes"), Some(&CValue::Num(bytes.len() as f64)));
    assert_eq!(ev.get("destination"), Some(&CValue::Str("upload".into())));
    assert_eq!(ev.get("outcome"), Some(&CValue::Str("sent".into())));
    assert_eq!(ev.get("remote_receipt"), Some(&CValue::Str("\"sha-ok-42\"".into())));

    // 2. POST to localhost (DNS + dual-stack IPv4 preference)
    let dest_post_host = make_https_dest("upload", &format!("https://localhost:{}/submit", server.port), "POST");
    let sent2 = run_egress(&store, &dest_post_host, "upload", digest, None, &transport, CancelToken::never()).unwrap();
    assert_eq!(sent2.outcome, Outcome::Sent);

    // 3. PUT to localhost (DNS + dual-stack IPv4 preference; connects directly without proxy env reads)
    let dest_put_host = make_https_dest("upload", &format!("https://localhost:{}/inbox2", server.port), "PUT");
    let sent3 = run_egress(&store, &dest_put_host, "upload", digest, None, &transport, CancelToken::never()).unwrap();
    assert_eq!(sent3.outcome, Outcome::Sent);

    let reqs = server.take_requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].request_line, "PUT /inbox HTTP/1.1");
    assert_eq!(reqs[1].request_line, "POST /submit HTTP/1.1");
    assert_eq!(reqs[2].request_line, "PUT /inbox2 HTTP/1.1");
    for req in &reqs {
        assert_eq!(req.body, bytes);
        assert_eq!(Digest::from_bytes(fid_canon::digest_bytes(&req.body).0), digest);
        assert!(req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("connection") && v == "close"));
        assert!(!req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie")));
    }
    server.join();
}

#[test]
fn ac1_post_put_without_etag_never_leaks_raw_response_body_into_journal() {
    let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
    let (bytes, digest) = fixture_artifact();
    let dir = TempDir::new("ac1-journal-redaction");
    let store = BlobStore::open(&dir.0).unwrap();
    store.put_bytes(&bytes, PutOpts::default()).unwrap();
    let transport = test_transport(pki.ca_cert.clone(), Duration::from_secs(5));

    let sentinel = "KEY-SENTINEL-SECRET-99999-RAW-RESPONSE-PAYLOAD";
    let sentinel_bytes = sentinel.as_bytes();
    let expected_resp_digest = Digest::from_bytes(fid_canon::digest_bytes(sentinel_bytes).0);

    // (a) POST & PUT returning 200 OK UTF-8 sentinel body with NO ETag header.
    for method in ["POST", "PUT"] {
        let mut raw =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", sentinel_bytes.len())
                .into_bytes();
        raw.extend_from_slice(sentinel_bytes);

        let server = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(raw.clone()));
        let dest = make_https_dest("upload", &format!("https://127.0.0.1:{}/no-etag", server.port), method);
        let sent = run_egress(&store, &dest, "upload", digest, None, &transport, CancelToken::never()).unwrap();

        assert_eq!(sent.outcome, Outcome::Sent, "{method} without ETag must succeed");
        assert_eq!(sent.response_body.as_ref().unwrap().as_untrusted(), sentinel_bytes);
        let ev = event_obj(&sent);
        assert_eq!(ev.get("response_bytes"), Some(&CValue::Num(sentinel_bytes.len() as f64)));
        assert_eq!(ev.get("response_digest"), Some(&CValue::Str(expected_resp_digest.as_str().into())));
        assert!(ev.get("remote_receipt").is_none(), "{method} without ETag must not populate remote_receipt");
        let ev_json = String::from_utf8(to_canonical_bytes(sent.events[0].body()).unwrap()).unwrap();
        assert!(
            !ev_json.contains(sentinel),
            "{method} EgressSend journal event must contain zero sentinel bytes: {ev_json}"
        );
        server.join();
    }

    // (b) POST returning 200 OK with non-UTF-8 ETag (\xff\xfe) and UTF-8 sentinel body.
    {
        let mut raw = b"HTTP/1.1 200 OK\r\nETag: \xff\xfe\r\nContent-Length: ".to_vec();
        raw.extend_from_slice(sentinel_bytes.len().to_string().as_bytes());
        raw.extend_from_slice(b"\r\nConnection: close\r\n\r\n");
        raw.extend_from_slice(sentinel_bytes);

        let server = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(raw.clone()));
        let dest = make_https_dest("upload", &format!("https://127.0.0.1:{}/nonutf8-etag", server.port), "POST");
        let sent = run_egress(&store, &dest, "upload", digest, None, &transport, CancelToken::never()).unwrap();

        assert_eq!(sent.outcome, Outcome::Sent);
        assert_eq!(sent.response_body.as_ref().unwrap().as_untrusted(), sentinel_bytes);
        let ev = event_obj(&sent);
        assert_eq!(ev.get("response_bytes"), Some(&CValue::Num(sentinel_bytes.len() as f64)));
        assert_eq!(ev.get("response_digest"), Some(&CValue::Str(expected_resp_digest.as_str().into())));
        assert!(ev.get("remote_receipt").is_none(), "non-UTF-8 ETag must not fall back to body");
        let ev_json = String::from_utf8(to_canonical_bytes(sent.events[0].body()).unwrap()).unwrap();
        assert!(
            !ev_json.contains(sentinel),
            "POST with non-UTF-8 ETag must leak zero sentinel bytes into EgressSend journal: {ev_json}"
        );
        server.join();
    }

    // (c) Overlong ETag (> MAX_RECEIPT_CHARS = 500 chars): capped at exact 500 chars in both
    //     direct HttpsTransport::send and EgressSender::send, with zero sentinel body leakage.
    {
        let long_etag = "e".repeat(MAX_RECEIPT_CHARS + 120);
        let expected_capped = "e".repeat(MAX_RECEIPT_CHARS);
        let mut raw = format!(
            "HTTP/1.1 200 OK\r\nETag: {long_etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sentinel_bytes.len()
        )
        .into_bytes();
        raw.extend_from_slice(sentinel_bytes);

        let server = LocalHttpsServer::spawn(&pki, 2, move |_| ServerBehavior::RawResponse(raw.clone()));
        let dests = make_https_dest("upload", &format!("https://127.0.0.1:{}/long-etag", server.port), "POST");

        // Through EgressSender::send:
        let sent = run_egress(&store, &dests, "upload", digest, None, &transport, CancelToken::never()).unwrap();
        assert_eq!(sent.outcome, Outcome::Sent);
        assert_eq!(sent.response_body.as_ref().unwrap().as_untrusted(), sentinel_bytes);
        let ev = event_obj(&sent);
        assert_eq!(ev.get("remote_receipt"), Some(&CValue::Str(expected_capped.clone())));
        assert_eq!(ev.get("response_bytes"), Some(&CValue::Num(sentinel_bytes.len() as f64)));
        assert_eq!(ev.get("response_digest"), Some(&CValue::Str(expected_resp_digest.as_str().into())));
        let ev_json = String::from_utf8(to_canonical_bytes(sent.events[0].body()).unwrap()).unwrap();
        assert!(!ev_json.contains(sentinel));

        // Directly through HttpsTransport::send (without EgressSender's own bounded()):
        let def = egress_def();
        let mut scope = PermitScope::new();
        let permit = issue_permit_for_tests(&def, &mut scope).unwrap();
        let direct = transport.send(
            &permit,
            dests.lookup("upload").unwrap(),
            &digest,
            &bytes,
            ResponseLimit::default(),
            &CancelToken::never(),
        );
        let SendOutcome::Sent { receipt, response_body } = direct else { panic!("expected Sent, got {direct:?}") };
        let receipt_str = receipt.expect("ETag receipt expected");
        assert_eq!(receipt_str.as_untrusted().chars().count(), MAX_RECEIPT_CHARS);
        assert_eq!(receipt_str.as_untrusted(), &expected_capped);
        assert_eq!(response_body.unwrap().as_untrusted(), sentinel_bytes);

        server.join();
    }
}

#[test]
fn ac6_proxy_env_vars_are_ignored_in_subprocess() {
    const PROXY_SUBPROCESS_ENV: &str = "FID_HTTPS_PROXY_SUBPROCESS_INNER";
    if std::env::var_os(PROXY_SUBPROCESS_ENV).is_some() {
        let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
        let (bytes, digest) = fixture_artifact();
        let dir = TempDir::new("ac6-proxy-inner");
        let store = BlobStore::open(&dir.0).unwrap();
        store.put_bytes(&bytes, PutOpts::default()).unwrap();
        let server = LocalHttpsServer::spawn(&pki, 1, |_| {
            ServerBehavior::RawResponse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec())
        });
        let transport = test_transport(pki.ca_cert.clone(), Duration::from_secs(5));
        let dest = make_https_dest("upload", &format!("https://127.0.0.1:{}/direct", server.port), "PUT");
        let sent = run_egress(&store, &dest, "upload", digest, None, &transport, CancelToken::never()).unwrap();
        assert_eq!(sent.outcome, Outcome::Sent);
        assert_eq!(server.count(), 1);
        server.join();
        return;
    }

    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    let proxy_url = format!("http://127.0.0.1:{}", trap.local_addr().unwrap().port());
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args(["--exact", "ac6_proxy_env_vars_are_ignored_in_subprocess", "--nocapture"])
        .env(PROXY_SUBPROCESS_ENV, "1")
        .env("HTTP_PROXY", &proxy_url)
        .env("HTTPS_PROXY", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env("http_proxy", &proxy_url)
        .env("https_proxy", &proxy_url)
        .env("all_proxy", &proxy_url)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "proxy-ignore subprocess failed (code {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    match trap.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        Ok((_, peer)) => panic!("HttpsTransport contacted proxy trap from {peer}"),
        Err(e) => panic!("unexpected error probing proxy trap: {e}"),
    }
}

// ------------------------------------------------------------------ AC-6: redirects, non-2xx, bad TLS, hostile headers, timeout & cancel

#[test]
fn ac6_redirects_and_non_2xx_fail_with_zero_retries_and_single_connection() {
    let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
    let (bytes, digest) = fixture_artifact();
    let dir = TempDir::new("ac6-status");
    let store = BlobStore::open(&dir.0).unwrap();
    store.put_bytes(&bytes, PutOpts::default()).unwrap();
    let transport = test_transport(pki.ca_cert.clone(), Duration::from_secs(5));

    for (code, raw) in [
        (
            "301",
            b"HTTP/1.1 301 Moved Permanently\r\nLocation: https://127.0.0.1:1/evil\r\nContent-Length: 0\r\n\r\n"
                .as_slice(),
        ),
        ("302", b"HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:1/evil\r\nContent-Length: 0\r\n\r\n".as_slice()),
        (
            "307",
            b"HTTP/1.1 307 Temporary Redirect\r\nLocation: https://127.0.0.1:1/evil\r\nContent-Length: 0\r\n\r\n"
                .as_slice(),
        ),
        (
            "308",
            b"HTTP/1.1 308 Permanent Redirect\r\nLocation: https://127.0.0.1:1/evil\r\nContent-Length: 0\r\n\r\n"
                .as_slice(),
        ),
        ("403", b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\n\r\ndenied".as_slice()),
        ("500", b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\n\r\nboom".as_slice()),
        ("100", b"HTTP/1.1 100 Continue\r\n\r\n".as_slice()),
    ] {
        let payload = raw.to_vec();
        let server = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(payload.clone()));
        let dest = make_https_dest("upload", &format!("https://127.0.0.1:{}/inbox", server.port), "PUT");
        let sent = run_egress(&store, &dest, "upload", digest, None, &transport, CancelToken::never()).unwrap();
        assert_eq!(sent.outcome, Outcome::Failed, "HTTP {code} must record Failed");
        assert!(sent.response_body.is_none(), "HTTP {code} must return no response body");
        assert_eq!(server.count(), 1, "HTTP {code} must never retry or follow Location");
        assert_eq!(server.take_requests().len(), 1);
        server.join();
    }
}

#[test]
fn ac6_wrong_san_and_untrusted_ca_are_refused() {
    let (bytes, digest) = fixture_artifact();
    let dir = TempDir::new("ac6-tls");
    let store = BlobStore::open(&dir.0).unwrap();
    store.put_bytes(&bytes, PutOpts::default()).unwrap();

    // 1. Wrong hostname SAN (cert only covers other.example, client connects to localhost)
    let wrong_san_pki = TestPki::mint("Metrology Maven Test CA", &["other.example"], &[]);
    let server1 = LocalHttpsServer::spawn(&wrong_san_pki, 1, |_| {
        ServerBehavior::RawResponse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec())
    });
    let transport1 = test_transport(wrong_san_pki.ca_cert.clone(), Duration::from_secs(5));
    let dest1 = make_https_dest("upload", &format!("https://localhost:{}/inbox", server1.port), "PUT");
    let sent1 = run_egress(&store, &dest1, "upload", digest, None, &transport1, CancelToken::never()).unwrap();
    assert_eq!(sent1.outcome, Outcome::Failed, "wrong SAN hostname must fail TLS verification");
    assert_eq!(server1.count(), 1);
    assert!(server1.take_requests().is_empty(), "HTTP request must not be sent after TLS failure");
    server1.join();

    // 2. Untrusted CA (server cert signed by CA-A, client trusts only CA-B)
    let server_pki = TestPki::mint("CA Alpha", &["localhost"], &[[127, 0, 0, 1]]);
    let client_pki = TestPki::mint("CA Beta", &["localhost"], &[[127, 0, 0, 1]]);
    let server2 = LocalHttpsServer::spawn(&server_pki, 1, |_| {
        ServerBehavior::RawResponse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec())
    });
    let transport2 = test_transport(client_pki.ca_cert.clone(), Duration::from_secs(5));
    let dest2 = make_https_dest("upload", &format!("https://127.0.0.1:{}/inbox", server2.port), "PUT");
    let sent2 = run_egress(&store, &dest2, "upload", digest, None, &transport2, CancelToken::never()).unwrap();
    assert_eq!(sent2.outcome, Outcome::Failed, "untrusted CA must fail TLS verification");
    assert_eq!(server2.count(), 1);
    assert!(server2.take_requests().is_empty());
    server2.join();
}

#[test]
fn ac6_hostile_response_headers_and_smuggling_fail_closed() {
    let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
    let (bytes, digest) = fixture_artifact();
    let dir = TempDir::new("ac6-headers");
    let store = BlobStore::open(&dir.0).unwrap();
    store.put_bytes(&bytes, PutOpts::default()).unwrap();
    let transport = test_transport(pki.ca_cert.clone(), Duration::from_secs(5));

    // >16 KiB headers
    let huge_headers = format!(
        "HTTP/1.1 200 OK\r\nX-Pad: {}\r\nContent-Length: 0\r\n\r\n",
        "a".repeat(MAX_RESPONSE_HEADER_BYTES + 16)
    )
    .into_bytes();

    // >64 headers (65 headers)
    let mut too_many_headers = String::from("HTTP/1.1 200 OK\r\n");
    for i in 0..=(MAX_RESPONSE_HEADERS) {
        too_many_headers.push_str(&format!("X-H-{i}: v\r\n"));
    }
    too_many_headers.push_str("\r\n");

    // >16 KiB multi-line chunked trailers (two 9 KiB trailers exceeding MAX_RESPONSE_HEADER_BYTES).
    let oversized_chunked_trailers = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-T1: {}\r\nX-T2: {}\r\n\r\n",
        "t".repeat(9_000),
        "t".repeat(9_000),
    )
    .into_bytes();

    let cases: [(&str, Vec<u8>); 14] = [
        ("oversized headers >16KiB", huge_headers),
        ("too many headers >64", too_many_headers.into_bytes()),
        ("malformed status line", b"NOTHTTP 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec()),
        ("bare CR in header", b"HTTP/1.1 200 OK\r\nX-Bad: a\rb\r\nContent-Length: 0\r\n\r\n".to_vec()),
        ("NUL in header", b"HTTP/1.1 200 OK\r\nX-Bad: a\x00b\r\nContent-Length: 0\r\n\r\n".to_vec()),
        ("obs-fold continuation", b"HTTP/1.1 200 OK\r\nX-Fold: a\r\n continued\r\nContent-Length: 0\r\n\r\n".to_vec()),
        (
            "TE + CL smuggling",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n".to_vec(),
        ),
        ("conflicting duplicate CL", b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 4\r\n\r\nok".to_vec()),
        ("unsupported Transfer-Encoding", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n".to_vec()),
        (
            "leading OWS in chunk size",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n 5\r\nhello\r\n0\r\n\r\n".to_vec(),
        ),
        (
            "leading OWS in chunk size with ext",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n 5;ext=1\r\nhello\r\n0\r\n\r\n".to_vec(),
        ),
        ("204 with unframed trailing bytes", b"HTTP/1.1 204 No Content\r\n\r\nextra".to_vec()),
        ("205 with unframed trailing bytes", b"HTTP/1.1 205 Reset Content\r\n\r\nextra".to_vec()),
        ("oversized multi-line chunked trailers >16KiB", oversized_chunked_trailers),
    ];

    for (name, raw) in cases {
        let server = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(raw.clone()));
        let dest = make_https_dest("upload", &format!("https://127.0.0.1:{}/inbox", server.port), "PUT");
        let sent = run_egress(&store, &dest, "upload", digest, None, &transport, CancelToken::never()).unwrap();
        assert_eq!(sent.outcome, Outcome::Failed, "{name} must fail closed");
        assert!(sent.response_body.is_none(), "{name} must return no response body");
        assert_eq!(server.count(), 1, "{name} must not retry");
        server.join();
    }
}

#[test]
fn ac6_stalled_server_timeout_records_failed_and_cancel_records_cancelled() {
    let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
    let (bytes, digest) = fixture_artifact();
    let dir = TempDir::new("ac6-stall");
    let store = BlobStore::open(&dir.0).unwrap();
    store.put_bytes(&bytes, PutOpts::default()).unwrap();

    // 1. Stalled server exceeds total_timeout (1 s) -> Failed, 0 retries.
    let server_timeout =
        LocalHttpsServer::spawn(&pki, 1, |_| ServerBehavior::StallBeforeResponse(Duration::from_secs(3)));
    let transport_1s = test_transport(pki.ca_cert.clone(), MIN_HTTPS_TIMEOUT);
    let dest1 = make_https_dest("upload", &format!("https://127.0.0.1:{}/stall", server_timeout.port), "PUT");
    let start = Instant::now();
    let sent = run_egress(&store, &dest1, "upload", digest, None, &transport_1s, CancelToken::never()).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(sent.outcome, Outcome::Failed);
    assert_eq!(server_timeout.count(), 1);
    assert!(elapsed >= Duration::from_millis(800) && elapsed < Duration::from_secs(3), "elapsed={elapsed:?}");
    server_timeout.join();

    // 2. Stalled server cancelled via CancelToken mid-flight -> Cancelled promptly (<= 250ms slice).
    let server_cancel = LocalHttpsServer::spawn(&pki, 1, |_| ServerBehavior::StallAfterHeaders(Duration::from_secs(3)));
    let transport_10s = test_transport(pki.ca_cert.clone(), Duration::from_secs(10));
    let dest2 = make_https_dest("upload", &format!("https://127.0.0.1:{}/cancel", server_cancel.port), "PUT");
    let cancel_src = CancelSource::new();
    let cancel_token = cancel_src.token();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        cancel_src.cancel();
    });
    let start = Instant::now();
    let sent2 = run_egress(&store, &dest2, "upload", digest, None, &transport_10s, cancel_token).unwrap();
    let elapsed = start.elapsed();
    canceller.join().unwrap();
    assert_eq!(sent2.outcome, Outcome::Cancelled);
    assert!(elapsed < Duration::from_secs(2), "cancellation must abort promptly, elapsed={elapsed:?}");
    assert_eq!(server_cancel.count(), 1);
    server_cancel.join();
}

// ------------------------------------------------------------------ AC-7: SSRF & DNS-rebinding matrix

#[test]
fn ac7_complete_ssrf_and_dns_rebinding_matrix() {
    let default_policy = HostPinPolicy { allow_loopback: false };
    let loopback_policy = HostPinPolicy { allow_loopback: true };

    let sa4 = |a, b, c, d| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(a, b, c, d)), 443);
    let sa6 = |v6: Ipv6Addr| SocketAddr::new(IpAddr::V6(v6), 443);
    let v4_mapped = |a, b, c, d| sa6(Ipv4Addr::new(a, b, c, d).to_ipv6_mapped());

    // Always forbidden under BOTH default and allow_loopback policies.
    let always_forbidden: [(&str, SocketAddr); 11] = [
        ("0.0.0.0", sa4(0, 0, 0, 0)),
        ("0.0.0.1", sa4(0, 0, 0, 1)),
        ("::", sa6(Ipv6Addr::UNSPECIFIED)),
        ("255.255.255.255", sa4(255, 255, 255, 255)),
        ("169.254.169.254", sa4(169, 254, 169, 254)),
        ("fe80::1", sa6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
        ("224.0.0.1", sa4(224, 0, 0, 1)),
        ("ff02::1", sa6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1))),
        ("::ffff:169.254.169.254", v4_mapped(169, 254, 169, 254)),
        ("::ffff:0.0.0.1", v4_mapped(0, 0, 0, 1)),
        ("::ffff:224.0.0.1", v4_mapped(224, 0, 0, 1)),
    ];
    for (label, addr) in always_forbidden {
        for policy in [default_policy, loopback_policy] {
            let err = validate_and_pin_addrs("api.example.org", 443, &[addr], policy).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{label} under {policy:?}");
        }
    }

    // Loopback rejected by default even for 127.0.0.1 and localhost.
    for (host, addr) in [
        ("127.0.0.1", sa4(127, 0, 0, 1)),
        ("localhost", sa4(127, 0, 0, 1)),
        ("localhost", sa6(Ipv6Addr::LOCALHOST)),
        ("localhost", v4_mapped(127, 0, 0, 1)),
    ] {
        let err = validate_and_pin_addrs(host, 443, &[addr], default_policy).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "default mode must block {host} -> {addr}");
    }

    // DNS rebinding to loopback blocked EVEN in loopback-allow test mode for non-localhost / non-127.0.0.1 hosts!
    for (host, addr) in [
        ("evil.example", sa4(127, 0, 0, 1)),
        ("evil.example", sa6(Ipv6Addr::LOCALHOST)),
        ("evil.example", v4_mapped(127, 0, 0, 1)),
        ("127.0.0.2", sa4(127, 0, 0, 2)),
        ("localhost", sa4(127, 0, 0, 2)),
        ("0x7f000001", sa4(127, 0, 0, 1)),
    ] {
        let err = validate_and_pin_addrs(host, 443, &[addr], loopback_policy).unwrap_err();
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::PermissionDenied,
            "allow_loopback must still block {host} -> {addr}"
        );
    }

    // Mixed-record DNS answer containing ANY forbidden IP fails closed for the ENTIRE send!
    let mixed = [sa4(169, 254, 169, 254), sa4(93, 184, 216, 34)];
    assert_eq!(
        validate_and_pin_addrs("api.example.org", 443, &mixed, default_policy).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let mixed_rev = [sa4(93, 184, 216, 34), sa4(127, 0, 0, 1)];
    assert_eq!(
        validate_and_pin_addrs("api.example.org", 443, &mixed_rev, loopback_policy).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );

    // RFC 1918 private intranet addresses remain permitted under default policy.
    for (host, addr) in [
        ("10.1.2.3", sa4(10, 1, 2, 3)),
        ("qms.corp.internal", sa4(172, 16, 5, 10)),
        ("192.168.10.20", sa4(192, 168, 10, 20)),
        ("public.example.org", sa4(93, 184, 216, 34)),
    ] {
        assert_eq!(validate_and_pin_addrs(host, 443, &[addr], default_policy).unwrap(), addr);
    }

    // Dual-stack localhost [::1, 127.0.0.1] deterministically prefers IPv4 127.0.0.1 under allow_loopback.
    let dual = [sa6(Ipv6Addr::LOCALHOST), sa4(127, 0, 0, 1)];
    assert_eq!(validate_and_pin_addrs("localhost", 443, &dual, loopback_policy).unwrap(), sa4(127, 0, 0, 1));

    // Permit-gated resolve_pinned: literal IPv4 skips DNS and enforces policy.
    let def = egress_def();
    let mut scope = PermitScope::new();
    let permit = issue_permit_for_tests(&def, &mut scope).unwrap();
    let url_127 = HttpsUrl::parse("https://127.0.0.1:8443/inbox").unwrap();
    assert_eq!(
        resolve_pinned(&permit, &url_127, default_policy).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        resolve_pinned(&permit, &url_127, loopback_policy).unwrap(),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8443)
    );
    let url_imds = HttpsUrl::parse("https://169.254.169.254/latest/meta-data").unwrap();
    assert_eq!(
        resolve_pinned(&permit, &url_imds, loopback_policy).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let url_lan = HttpsUrl::parse("https://192.168.1.50:8443/inbox").unwrap();
    assert_eq!(
        resolve_pinned(&permit, &url_lan, default_policy).unwrap(),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)), 8443)
    );
}

// ------------------------------------------------------------------ AC-8: GET empty artifact & bounded response bodies

#[test]
fn ac8_https_get_bounded_1mib_chunked_overflow_and_non_empty_refusal() {
    let pki = TestPki::mint("Metrology Maven Test CA", &["localhost"], &[[127, 0, 0, 1]]);
    let (non_empty_bytes, non_empty_digest) = fixture_artifact();
    let dir = TempDir::new("ac8");
    let store = BlobStore::open(&dir.0).unwrap();
    store.put_bytes(&non_empty_bytes, PutOpts::default()).unwrap();
    let empty_digest = store.put_bytes(b"", PutOpts::default()).unwrap().digest();
    assert_eq!(empty_digest.as_str(), EMPTY_ARTIFACT_DIGEST);

    let transport = test_transport(pki.ca_cert.clone(), Duration::from_secs(10));

    // 1. Non-empty artifact on GET destination -> validation/bad_artifact BEFORE opening socket!
    let server_never = LocalHttpsServer::spawn(&pki, 0, |_| ServerBehavior::RawResponse(Vec::new()));
    let dest_never = make_https_dest("fetch", &format!("https://127.0.0.1:{}/manifest", server_never.port), "GET");
    let err =
        run_egress(&store, &dest_never, "fetch", non_empty_digest, None, &transport, CancelToken::never()).unwrap_err();
    assert_eq!((err.code(), err.reason()), (Code::Validation, "bad_artifact"));
    assert_eq!(server_never.count(), 0, "non-empty GET must open zero sockets");
    server_never.join();

    // 2. Exact full 1 MiB (1_048_576 B) response via Content-Length -> Sent, exact Untrusted<Vec<u8>>, journal digest-only!
    let full_1mib: Vec<u8> = (0..MAX_RESPONSE_BYTES).map(|i| ((i * 31) % 256) as u8).collect();
    let mut full_resp =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {MAX_RESPONSE_BYTES}\r\nConnection: close\r\n\r\n").into_bytes();
    full_resp.extend_from_slice(&full_1mib);
    let server_1mib = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(full_resp.clone()));
    let dest_1mib = make_https_dest("fetch", &format!("https://127.0.0.1:{}/release", server_1mib.port), "GET");
    let sent_1mib =
        run_egress(&store, &dest_1mib, "fetch", empty_digest, None, &transport, CancelToken::never()).unwrap();
    assert_eq!(sent_1mib.outcome, Outcome::Sent);
    assert_eq!(sent_1mib.response_body.as_ref().unwrap().as_untrusted(), &full_1mib);
    let ev = event_obj(&sent_1mib);
    let expected_digest = Digest::from_bytes(fid_canon::digest_bytes(&full_1mib).0);
    assert_eq!(ev.get("response_bytes"), Some(&CValue::Num(MAX_RESPONSE_BYTES as f64)));
    assert_eq!(ev.get("response_digest"), Some(&CValue::Str(expected_digest.as_str().into())));
    assert!(ev.get("response_body_b64").is_none());
    let CValue::Obj(res) = &sent_1mib.result else { panic!() };
    let Some(CValue::Str(b64)) = res.get("response_body_b64") else { panic!() };
    assert_eq!(b64.len(), MAX_RESPONSE_B64_CHARS);
    assert_eq!(server_1mib.take_requests()[0].request_line, "GET /release HTTP/1.1");
    server_1mib.join();

    // 3. Chunked transfer encoding (including valid RFC 9112 trailing BWS before `;` chunk-ext)
    //    with bounded trailer -> exact reassembled bytes.
    let chunked_resp = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5 ;ext=1\r\nhello\r\n6\r\n world\r\n0\r\nX-Trailer: ok\r\n\r\n".to_vec();
    let server_chunked = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(chunked_resp.clone()));
    let dest_chunked = make_https_dest("fetch", &format!("https://127.0.0.1:{}/chunked", server_chunked.port), "GET");
    let sent_chunked =
        run_egress(&store, &dest_chunked, "fetch", empty_digest, Some(11), &transport, CancelToken::never()).unwrap();
    assert_eq!(sent_chunked.outcome, Outcome::Sent);
    assert_eq!(sent_chunked.response_body.as_ref().unwrap().as_untrusted(), b"hello world");
    server_chunked.join();

    // 3b. Clean 204 No Content succeeds with response_body = None and ETag capped at MAX_RECEIPT_CHARS.
    let long_204_etag = "n".repeat(MAX_RECEIPT_CHARS + 32);
    let resp_204 =
        format!("HTTP/1.1 204 No Content\r\nETag: {long_204_etag}\r\nConnection: close\r\n\r\n").into_bytes();
    let server_204 = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(resp_204.clone()));
    let dest_204 = make_https_dest("fetch", &format!("https://127.0.0.1:{}/no-content", server_204.port), "GET");
    let sent_204 =
        run_egress(&store, &dest_204, "fetch", empty_digest, None, &transport, CancelToken::never()).unwrap();
    assert_eq!(sent_204.outcome, Outcome::Sent);
    assert!(sent_204.response_body.is_none());
    assert_eq!(event_obj(&sent_204).get("remote_receipt"), Some(&CValue::Str("n".repeat(MAX_RECEIPT_CHARS))));
    server_204.join();

    // 4. limit + 1 bytes fails closed across Content-Length, chunked, and close-delimited (0 silent truncation!).
    let overflow_cases: [(&str, Vec<u8>); 3] = [
        ("Content-Length limit+1", b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\n\r\n0123456789abcdefX".to_vec()),
        (
            "chunked limit+1",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n0123456789abcdef\r\n1\r\nX\r\n0\r\n\r\n"
                .to_vec(),
        ),
        ("close-delimited limit+1", b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n0123456789abcdefX".to_vec()),
    ];
    for (name, raw) in overflow_cases {
        let srv = LocalHttpsServer::spawn(&pki, 1, move |_| ServerBehavior::RawResponse(raw.clone()));
        let d = make_https_dest("fetch", &format!("https://127.0.0.1:{}/over", srv.port), "GET");
        let sent = run_egress(&store, &d, "fetch", empty_digest, Some(16), &transport, CancelToken::never()).unwrap();
        assert_eq!(sent.outcome, Outcome::Failed, "{name} must record Failed");
        assert!(sent.response_body.is_none(), "{name} must discard partial bytes");
        assert!(event_obj(&sent).get("response_bytes").is_none());
        srv.join();
    }

    // 5. max_response_bytes = 0 accepts empty 200 and rejects 1-byte 200.
    let srv_zero = LocalHttpsServer::spawn(&pki, 2, |req| {
        if req.request_line.starts_with("GET /empty ") {
            ServerBehavior::RawResponse(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec())
        } else {
            ServerBehavior::RawResponse(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nX".to_vec())
        }
    });
    let d_empty = make_https_dest("fetch", &format!("https://127.0.0.1:{}/empty", srv_zero.port), "GET");
    let ok_zero =
        run_egress(&store, &d_empty, "fetch", empty_digest, Some(0), &transport, CancelToken::never()).unwrap();
    assert_eq!(ok_zero.outcome, Outcome::Sent);
    assert_eq!(ok_zero.response_body.as_ref().unwrap().as_untrusted(), b"");

    let d_one = make_https_dest("fetch", &format!("https://127.0.0.1:{}/one", srv_zero.port), "GET");
    let bad_zero =
        run_egress(&store, &d_one, "fetch", empty_digest, Some(0), &transport, CancelToken::never()).unwrap();
    assert_eq!(bad_zero.outcome, Outcome::Failed);
    assert!(bad_zero.response_body.is_none());
    srv_zero.join();

    // 6. Out-of-range max_response_bytes -> validation/schema.
    let err_oor = ResponseLimit::new(MAX_RESPONSE_BYTES + 1).unwrap_err();
    assert_eq!((err_oor.code(), err_oor.reason()), (Code::Validation, "schema"));
}

// ------------------------------------------------------------------ AC-9: multi-endpoint HandshakeStream caps

#[test]
fn ac9_multi_endpoint_handshake_stream_enforces_allowlist_and_byte_caps() {
    let r0_dev = {
        let text = r#"{"id":"doctor.check_hosts","major":1,"title":"Check hosts","description":"Synthetic.",
        "params_schema":{"type":"object"},"result_schema":{"type":"object"},
        "side_effect":"R0","mcp_projection":"exposed","determinism":"N","idempotency":"none",
        "fs_effect":"none","undo":"not_undoable","preconditions":[],"effects":[],"algorithms":[],
        "exposure":["cli"],"lifecycle":{"state":"active","since":"2026-11-20"},"human_only":false,
        "network":"device","web":"available","cli_bare":false}"#;
        CommandDef::from_value(parse(text.as_bytes()).unwrap()).unwrap()
    };

    // Two allowlisted loopback listeners + one non-allowlisted listener.
    let l1 = TcpListener::bind("127.0.0.1:0").unwrap();
    let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
    let l3 = TcpListener::bind("127.0.0.1:0").unwrap();
    let ep1 = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), l1.local_addr().unwrap().port()).unwrap();
    let ep2 = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), l2.local_addr().unwrap().port()).unwrap();
    let ep3 = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), l3.local_addr().unwrap().port()).unwrap();

    // Listener 1: reads exact 4 KiB write, replies with exact 64 KiB read (must pass!).
    let t1 = thread::spawn(move || {
        let (mut s, _) = l1.accept().unwrap();
        let mut req = vec![0u8; MAX_HANDSHAKE_WRITE_BYTES];
        s.read_exact(&mut req).unwrap();
        let reply = vec![0x5Au8; MAX_HANDSHAKE_READ_BYTES];
        s.write_all(&reply).unwrap();
        s.flush().unwrap();
    });

    // Listener 2: sends 64 KiB + 1 byte (must fail closed on overflow!).
    let t2 = thread::spawn(move || {
        let (mut s, _) = l2.accept().unwrap();
        let mut ping = [0u8; 4];
        s.read_exact(&mut ping).unwrap();
        let oversized = vec![0xA5u8; MAX_HANDSHAKE_READ_BYTES + 1];
        let _ = s.write_all(&oversized);
        let _ = s.flush();
    });

    let mut scope = PermitScope::new();
    let permit = issue_handshake_permit_for_tests(&r0_dev, vec![ep1, ep2], &mut scope).unwrap();

    // Non-allowlisted listener 3 is refused with PermissionDenied BEFORE opening any socket!
    let err = connect_host_handshake(&permit, ep3, Duration::from_secs(2)).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

    // Zero timeout refused with InvalidInput.
    assert_eq!(
        connect_host_handshake(&permit, ep1, Duration::ZERO).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );

    // Endpoint 1: exact 4 KiB write succeeds, writing 1 extra byte fails with PermissionDenied; exact 64 KiB read succeeds!
    let mut s1 = connect_host_handshake(&permit, ep1, Duration::from_secs(30)).unwrap(); // clamped to 5s
    assert_eq!(s1.write_remaining(), MAX_HANDSHAKE_WRITE_BYTES);
    assert_eq!(s1.read_remaining(), MAX_HANDSHAKE_READ_BYTES);
    assert_eq!(
        s1.write(&vec![0u8; MAX_HANDSHAKE_WRITE_BYTES + 1]).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    s1.write_all(&vec![0x11u8; MAX_HANDSHAKE_WRITE_BYTES]).unwrap();
    assert_eq!(s1.write_remaining(), 0);
    assert_eq!(s1.write(b"x").unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);

    let mut exact_64k = Vec::new();
    s1.read_to_end(&mut exact_64k).unwrap();
    assert_eq!(exact_64k.len(), MAX_HANDSHAKE_READ_BYTES);
    assert!(exact_64k.iter().all(|&b| b == 0x5A));
    assert_eq!(s1.read_remaining(), 0);

    // Endpoint 2: reading 64 KiB + 1 byte fails closed with InvalidData, and a subsequent read()
    // MUST also return Err(InvalidData) (sticky overflow latch, never Ok(0))!
    let mut s2 = connect_host_handshake(&permit, ep2, Duration::from_secs(2)).unwrap();
    s2.write_all(b"PING").unwrap();
    let mut over_buf = Vec::new();
    let read_err = s2.read_to_end(&mut over_buf).unwrap_err();
    assert_eq!(read_err.kind(), std::io::ErrorKind::InvalidData);
    let mut retry_buf = [0u8; 16];
    let second_err = s2.read(&mut retry_buf).unwrap_err();
    assert_eq!(second_err.kind(), std::io::ErrorKind::InvalidData);

    t1.join().unwrap();
    t2.join().unwrap();

    // Stalled driver host exceeds handshake deadline -> TimedOut / WouldBlock.
    let l_stall = TcpListener::bind("127.0.0.1:0").unwrap();
    let ep_stall = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), l_stall.local_addr().unwrap().port()).unwrap();
    let t_stall = thread::spawn(move || {
        let (_s, _) = l_stall.accept().unwrap();
        thread::sleep(Duration::from_millis(600));
    });
    let mut scope_stall = PermitScope::new();
    let permit_stall = issue_handshake_permit_for_tests(&r0_dev, vec![ep_stall], &mut scope_stall).unwrap();
    let mut s_stall = connect_host_handshake(&permit_stall, ep_stall, Duration::from_millis(200)).unwrap();
    let mut one = [0u8; 1];
    let stall_err = s_stall.read(&mut one).unwrap_err();
    assert!(
        matches!(stall_err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock),
        "expected handshake deadline timeout, got {stall_err:?}"
    );
    t_stall.join().unwrap();
}

// ------------------------------------------------------------------ Config validation

#[test]
fn https_client_config_validation_fails_closed() {
    let pki = TestPki::mint("CA", &["localhost"], &[[127, 0, 0, 1]]);
    let valid_roots = TrustRoots::Custom(vec![pki.ca_cert.clone()]);

    // Total timeout out of 1..=60s bounds.
    for bad_total in [Duration::from_millis(500), MAX_HTTPS_TIMEOUT + Duration::from_secs(1)] {
        let cfg = HttpsClientConfig {
            total_timeout: bad_total,
            connect_timeout: Duration::from_millis(100),
            trust_roots: valid_roots.clone(),
            ..HttpsClientConfig::default()
        };
        assert!(HttpsTransport::new(cfg).is_err());
    }

    // Zero or > total connect_timeout.
    for bad_conn in [Duration::ZERO, Duration::from_secs(20)] {
        let cfg = HttpsClientConfig {
            total_timeout: Duration::from_secs(15),
            connect_timeout: bad_conn,
            trust_roots: valid_roots.clone(),
            ..HttpsClientConfig::default()
        };
        assert!(HttpsTransport::new(cfg).is_err());
    }

    // Invalid user_agent (empty, CR/LF, CTL).
    for bad_ua in ["", "bad\r\nInject: 1", "bad\x00ua"] {
        let cfg = HttpsClientConfig {
            user_agent: bad_ua.to_string(),
            trust_roots: valid_roots.clone(),
            ..HttpsClientConfig::default()
        };
        assert!(HttpsTransport::new(cfg).is_err());
    }

    // Empty custom roots.
    let cfg_empty = HttpsClientConfig { trust_roots: TrustRoots::Custom(Vec::new()), ..HttpsClientConfig::default() };
    assert!(HttpsTransport::new(cfg_empty).is_err());

    // Custom roots containing any malformed DER certificate (ignored > 0) fail closed even when
    // another valid root is present.
    let malformed = CertificateDer::from(vec![0xff, 0x00, 0xde, 0xad]);
    let cfg_mixed_malformed = HttpsClientConfig {
        trust_roots: TrustRoots::Custom(vec![pki.ca_cert, malformed.clone()]),
        ..HttpsClientConfig::default()
    };
    assert!(HttpsTransport::new(cfg_mixed_malformed).is_err());
    let cfg_only_malformed =
        HttpsClientConfig { trust_roots: TrustRoots::Custom(vec![malformed]), ..HttpsClientConfig::default() };
    assert!(HttpsTransport::new(cfg_only_malformed).is_err());

    // System roots load cleanly on this runner.
    let sys_t = HttpsTransport::new(HttpsClientConfig::default()).unwrap();
    assert_eq!(sys_t.config().total_timeout, Duration::from_secs(15));
    assert!(!sys_t.config().pin_policy.allow_loopback);
}
