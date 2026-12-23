//! End-to-end `Bus::execute` integration tests wired to real `fid_net::HttpsTransport` and
//! `fid_net::connect_host_handshake` (`CORE.BUS.PIPE.STAGE` + `CORE.BUS.POL.EGRESS` AC-1,
//! AC-2, AC-6, AC-8, AC-9; `D-059`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, EntityRef, Event, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, SettingKey,
    StateView, ValidParams,
};
use fid_bus::pipeline::{
    Bus, BusEnv, BusParts, Call, CommandResult, CommitHook, CommitRecord, EgressConfig, HandshakeHostsSource,
    Invocation, RecordJournal, StagedFold, Watch,
};
use fid_bus::policy::egress::{
    command_defs as egress_command_defs, ApprovalDialog, Destinations, DestinationsError, DestinationsSource,
    EgressPrompt, HostEndpoint, HostIp, OwnedTransports, EMPTY_ARTIFACT_DIGEST,
};
use fid_bus::policy::projection::{
    RequestBook, RequestId, REQUEST_APPROVED, REQUEST_FILED, REQUEST_REJECTED, REQUEST_WITHDRAWN,
};
use fid_bus::principal::{
    Channel, ChannelKind, ClientId, ConfirmMethod, Identity, OsUser, PresenceOutcome, PrincipalId, SessionId,
    SessionKey, SessionTable,
};
use fid_bus::route::{BranchHook, SessionRouter};
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{digest_bytes, parse, CValue, Digest};
use fid_journal::branch::{BranchName, Branches, EventSource};
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, Streams};
use fid_journal::{EntryTime, Journal, Manifests, GENESIS_PREV};
use fid_net::{connect_host_handshake, HostPinPolicy, HttpsClientConfig, HttpsTransport, TrustRoots};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
use fid_store::cas::{BlobStore, PutOpts};
use fid_store::ProjectLocation;
use fid_types::{CommandId, Digest as TypesDigest};
use fid_uuid::Uuid;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustls::ServerConnection;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MANIFEST: Digest = Digest([0x77; 32]);
const STREAM: &str = "record";
const MAIN: &str = "main";

// ------------------------------------------------------------------ ephemeral Ed25519 X.509 v3 PKI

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
    der_seq(&[der_oid(&[0x2b, 0x65, 0x70])])
}

fn der_name_cn(cn: &str) -> Vec<u8> {
    let atv = der_seq(&[der_oid(&[0x55, 0x04, 0x03]), der_tlv(0x0c, cn.as_bytes())]);
    der_seq(&[der_set(&[atv])])
}

fn der_validity() -> Vec<u8> {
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
    CertificateDer::from(der_seq(&[tbs, der_alg_ed25519(), der_bit_string(0, sig.as_ref())]))
}

struct TestPki {
    ca_cert: CertificateDer<'static>,
    leaf_cert: CertificateDer<'static>,
    leaf_key_pkcs8: Vec<u8>,
}

impl TestPki {
    fn mint() -> Self {
        let rng = SystemRandom::new();
        let ca_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ca_key = Ed25519KeyPair::from_pkcs8(ca_pkcs8.as_ref()).unwrap();
        let ca_bc = der_ext(&[0x55, 0x1d, 0x13], true, &der_seq(&[der_tlv(0x01, &[0xff])]));
        let ca_ku = der_ext(&[0x55, 0x1d, 0x0f], true, &der_bit_string(1, &[0x06]));
        let ca_cert =
            sign_x509_v3(1, "BusEgressCA", "BusEgressCA", ca_key.public_key().as_ref(), &[ca_bc, ca_ku], &ca_key);

        let leaf_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let leaf_key = Ed25519KeyPair::from_pkcs8(leaf_pkcs8.as_ref()).unwrap();
        let leaf_bc = der_ext(&[0x55, 0x1d, 0x13], true, &der_seq(&[]));
        let leaf_ku = der_ext(&[0x55, 0x1d, 0x0f], true, &der_bit_string(7, &[0x80]));
        let leaf_eku = der_ext(
            &[0x55, 0x1d, 0x25],
            false,
            &der_seq(&[der_oid(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01])]),
        );
        let san = der_ext(
            &[0x55, 0x1d, 0x11],
            false,
            &der_seq(&[der_tlv(0x82, b"localhost"), der_tlv(0x87, &[127, 0, 0, 1])]),
        );
        let leaf_cert = sign_x509_v3(
            2,
            "BusEgressCA",
            "localhost",
            leaf_key.public_key().as_ref(),
            &[leaf_bc, leaf_ku, leaf_eku, san],
            &ca_key,
        );
        TestPki { ca_cert, leaf_cert, leaf_key_pkcs8: leaf_pkcs8.as_ref().to_vec() }
    }

    fn server_config(&self) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key_pkcs8.clone()));
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![self.leaf_cert.clone()], key)
                .unwrap(),
        )
    }
}

struct RecordedRequest {
    request_line: String,
    body: Vec<u8>,
}

struct LocalHttpsServer {
    port: u16,
    connections: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LocalHttpsServer {
    fn spawn(pki: &TestPki, max_conns: usize, response: impl Fn(&RecordedRequest) -> Vec<u8> + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = pki.server_config();
        let connections = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let conns_bg = Arc::clone(&connections);
        let reqs_bg = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            for _ in 0..max_conns {
                let Ok((mut tcp, _)) = listener.accept() else { break };
                conns_bg.fetch_add(1, Ordering::SeqCst);
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
                let mut conn = ServerConnection::new(Arc::clone(&cfg)).unwrap();
                while conn.is_handshaking() {
                    if conn.complete_io(&mut tcp).is_err() {
                        break;
                    }
                }
                let mut stream = rustls::Stream::new(&mut conn, &mut tcp);
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let header_end = loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break None,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                break Some(pos + 4);
                            }
                        }
                    }
                };
                let Some(end) = header_end else { continue };
                let head_str = String::from_utf8_lossy(&raw[..end]);
                let mut lines = head_str.split("\r\n");
                let request_line = lines.next().unwrap_or_default().to_string();
                let content_len: usize = lines
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
                    })
                    .unwrap_or(0);
                let mut body = raw[end..].to_vec();
                while body.len() < content_len {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&buf[..n]),
                    }
                }
                body.truncate(content_len);
                let rec = RecordedRequest { request_line, body };
                let reply = response(&rec);
                reqs_bg.lock().unwrap().push(rec);
                let _ = stream.write_all(&reply);
                let _ = stream.flush();
                conn.send_close_notify();
                let _ = conn.complete_io(&mut tcp);
            }
        });
        LocalHttpsServer { port, connections, requests, handle: Some(handle) }
    }
}

impl Drop for LocalHttpsServer {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
            let _ = h.join();
        }
    }
}

// ------------------------------------------------------------------ bus harness helpers

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("fid-net-bus-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        let p = std::path::absolute(std::env::temp_dir().join(name)).unwrap();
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

fn manifests() -> Manifests {
    Manifests { registry: MANIFEST, kernel: Digest([0x22; 32]), kernel_state: None }
}

fn cid(s: &str) -> CommandId {
    CommandId::parse(s).unwrap()
}

fn json(s: &str) -> CValue {
    parse(s.as_bytes()).unwrap()
}

struct TestChannel {
    kind: ChannelKind,
    identity: Identity,
    session: SessionKey,
}

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        self.kind
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

struct TestEnv(AtomicU64);

impl BusEnv for TestEnv {
    fn now(&self) -> EntryTime {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let mono_ns = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: format_utc(since), mono_ns, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        99
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.0.fetch_add(1, Ordering::SeqCst));
        RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n))
    }
}

struct ConfirmDialog {
    os_user: OsUser,
    prompts: Mutex<Vec<EgressPrompt>>,
}

impl ApprovalDialog for ConfirmDialog {
    fn confirm(&self, prompt: &EgressPrompt, _deadline: Duration) -> PresenceOutcome {
        self.prompts.lock().unwrap().push(prompt.clone());
        PresenceOutcome::Confirmed { os_user: self.os_user.clone(), method: ConfirmMethod::GuiPrompt }
    }
}

struct FixedDestinations(Destinations);

impl DestinationsSource for FixedDestinations {
    fn load(&self) -> Result<Destinations, DestinationsError> {
        Ok(self.0.clone())
    }
}

struct BookHook(Mutex<RequestBook>);

struct BookStage<'a> {
    hook: &'a BookHook,
    copy: RequestBook,
}

impl CommitHook for BookHook {
    fn name(&self) -> &str {
        "requests"
    }
    fn watch(&self) -> Watch {
        Watch::Effects(
            [REQUEST_FILED, REQUEST_APPROVED, REQUEST_WITHDRAWN, REQUEST_REJECTED]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        )
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(BookStage { hook: self, copy: self.0.lock().unwrap().clone() }))
    }
}

impl StagedFold for BookStage<'_> {
    fn precommit(&mut self, r: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        self.copy.apply_entry(r.origin().unwrap(), events)
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        *self.hook.0.lock().unwrap() = self.copy;
        Ok(())
    }
}

struct EmptyView(Digest);

impl StateView for EmptyView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> Digest {
        self.0
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

fn https_transport(pki: &TestPki) -> Arc<HttpsTransport> {
    let cfg = HttpsClientConfig {
        trust_roots: TrustRoots::Custom(vec![pki.ca_cert.clone()]),
        pin_policy: HostPinPolicy { allow_loopback: true },
        ..HttpsClientConfig::default()
    };
    Arc::new(HttpsTransport::new(cfg).unwrap())
}

fn build_egress_bus(
    dir: &TempDir,
    store: Arc<BlobStore>,
    destinations: Destinations,
    transport: Arc<HttpsTransport>,
    dialog: Option<Arc<dyn ApprovalDialog>>,
) -> (Bus, Arc<Journal>, Arc<BookHook>) {
    let (loc, lock) = ProjectLocation::create(&dir.0.join("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.0.join("alog"), ActivityLogConfig::default(), manifests()));
    let branch_hook = Arc::new(BranchHook::new(Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0))));
    let router = Arc::new(SessionRouter::with_branches(
        BranchName::parse(MAIN).unwrap(),
        Arc::clone(&branch_hook) as Arc<dyn fid_bus::BranchState>,
    ));
    let defs = egress_command_defs().unwrap();
    let table =
        Arc::new(CommandTable::build(MANIFEST, defs, Catalogue::geo_frame().unwrap(), &ContextTypes::new()).unwrap());
    let book_hook = Arc::new(BookHook(Mutex::new(RequestBook::new())));

    let mut bus = Bus::new(BusParts {
        table,
        handlers: HandlerSet::new(),
        router,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn fid_bus::BranchState>);
    bus.register_hook(Arc::clone(&book_hook) as Arc<dyn CommitHook>);
    bus.set_egress(EgressConfig {
        store,
        destinations: Arc::new(FixedDestinations(destinations)),
        transports: OwnedTransports { network_root: None, https: Some(transport) },
        approval_dialog: dialog,
    });
    (bus, journal, book_hook)
}

/// End-to-end AC-1 + AC-2 + AC-6 + AC-8 over real `Bus::execute` and real `fid_net::HttpsTransport`.
#[test]
fn bus_execute_egress_end_to_end_https_put_agent_approval_get_response_and_3xx_fail() {
    let pki = TestPki::mint();
    let dir = TempDir::new("e2e");
    let store = Arc::new(BlobStore::open(&dir.0.join("cas")).unwrap());

    let fixture_bytes =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/bus/pol/egress/artifact.bin"))
            .unwrap();
    let art_digest = store.put(fixture_bytes.as_slice(), PutOpts::default()).unwrap().digest();
    let empty_digest = store.put(&b""[..], PutOpts::default()).unwrap().digest();
    assert_eq!(empty_digest.as_str(), EMPTY_ARTIFACT_DIGEST);

    let server = LocalHttpsServer::spawn(&pki, 4, |req| {
        if req.request_line.starts_with("GET /poll") {
            b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\nhello-world".to_vec()
        } else if req.request_line.starts_with("POST /redirect") {
            b"HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1/other\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec()
        }
    });

    let dests = Destinations::from_value(&json(&format!(
        r#"[
            {{"id":"upload","kind":"https","url":"https://127.0.0.1:{p}/upload","method":"PUT"}},
            {{"id":"poll","kind":"https","url":"https://127.0.0.1:{p}/poll","method":"GET"}},
            {{"id":"redir","kind":"https","url":"https://127.0.0.1:{p}/redirect","method":"POST"}}
        ]"#,
        p = server.port
    )))
    .unwrap();

    let dialog = Arc::new(ConfirmDialog { os_user: OsUser::new("alice").unwrap(), prompts: Mutex::new(Vec::new()) });
    let (bus, journal, book_hook) = build_egress_bus(
        &dir,
        store,
        dests,
        https_transport(&pki),
        Some(Arc::clone(&dialog) as Arc<dyn ApprovalDialog>),
    );

    let mut sessions = SessionTable::new();
    let mut alice_id = Identity::new(PrincipalId::new("alice").unwrap());
    alice_id.os_user = Some(OsUser::new("alice").unwrap());
    let gui = TestChannel {
        kind: ChannelKind::Gui,
        identity: alice_id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };
    let mut agent_id = Identity::new(PrincipalId::new("claude").unwrap());
    agent_id.client_id = Some(ClientId::new("claude").unwrap());
    let mcp = TestChannel {
        kind: ChannelKind::Mcp,
        identity: agent_id,
        session: sessions.open_session(SessionId::new("mcp-claude").unwrap()).unwrap(),
    };

    // 1. AC-1: Human GUI call sends fixture bytes over TLS and commits EgressSend { outcome: sent }.
    let put_params = json(&format!(r#"{{"artifact":"{}","destination":"upload"}}"#, art_digest.as_str()));
    let inv_put = Invocation::new(cid("egress.send@1"), put_params.clone());
    let view0 = EmptyView(GENESIS_PREV);
    let CommandResult::Done { result: Some(res1), events: ev1, entry: Some(h1), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &inv_put).unwrap()
    else {
        panic!("expected Done")
    };
    assert_eq!(dialog.prompts.lock().unwrap().len(), 1);
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    {
        let reqs = server.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(digest_bytes(&reqs[0].body).0, art_digest.to_bytes());
    }
    assert_eq!(ev1.len(), 1);
    assert_eq!(ev1[0].type_id().as_str(), "EgressSend");
    let CValue::Obj(res_obj) = res1 else { panic!() };
    assert_eq!(res_obj.get("outcome"), Some(&CValue::Str("sent".into())));

    // 2. AC-2: MCP agent call files Pending request with ZERO dialog prompt & ZERO connections;
    //    Human approval via `approval_of` sends ONCE and commits `[EgressSend, RequestApproved]`.
    let agent_view = EmptyView(h1);
    let CommandResult::Pending { request_id, .. } = bus
        .execute(&Call { sessions: &sessions, channel: &mcp, view: &agent_view, roots: &NoRoots }, &inv_put)
        .unwrap()
    else {
        panic!("expected Pending")
    };
    assert_eq!(dialog.prompts.lock().unwrap().len(), 1, "agent filing must never prompt dialog");
    assert_eq!(server.connections.load(Ordering::SeqCst), 1, "agent filing must never open a socket");

    let mut approve_inv = Invocation::new(cid("egress.send@1"), put_params);
    approve_inv.approval_of = Some(request_id);
    let book_snap = book_hook.0.lock().unwrap().clone();
    let book_view = book_snap.view(h1);
    let CommandResult::Done { events: ev2, entry: Some(h2), .. } = bus
        .execute(&Call { sessions: &sessions, channel: &gui, view: &book_view, roots: &NoRoots }, &approve_inv)
        .unwrap()
    else {
        panic!("expected approved Done")
    };
    assert_eq!(server.connections.load(Ordering::SeqCst), 2);
    assert_eq!(ev2.len(), 2);
    assert_eq!(ev2[0].type_id().as_str(), "EgressSend");
    assert_eq!(ev2[1].type_id().as_str(), REQUEST_APPROVED);
    // Verify EventSource::BusApproval was recorded in the committed entry header.
    let mut found_bus_approval = false;
    journal
        .for_each_verified_entry::<()>(|ve| {
            if ve.header().hash == h2 {
                assert_eq!(ve.header().event_source(0).unwrap(), EventSource::Handler);
                assert_eq!(ve.header().event_source(1).unwrap(), EventSource::BusApproval);
                found_bus_approval = true;
            }
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert!(found_bus_approval);

    // 3. AC-8: HTTPS GET with empty artifact returns `response_body_b64`, while journal EgressSend
    //    event stores ONLY `response_bytes` + `response_digest` (never raw response body).
    let get_inv = Invocation::new(
        cid("egress.send@1"),
        json(&format!(r#"{{"artifact":"{}","destination":"poll","max_response_bytes":64}}"#, EMPTY_ARTIFACT_DIGEST)),
    );
    let view2 = EmptyView(h2);
    let CommandResult::Done { result: Some(CValue::Obj(get_res)), events: get_ev, entry: Some(h3), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view2, roots: &NoRoots }, &get_inv).unwrap()
    else {
        panic!("expected GET Done")
    };
    assert_eq!(get_res.get("outcome"), Some(&CValue::Str("sent".into())));
    assert_eq!(get_res.get("response_bytes"), Some(&CValue::Num(11.0)));
    assert_eq!(get_res.get("response_body_b64"), Some(&CValue::Str("aGVsbG8td29ybGQ=".into())));
    let CValue::Obj(ev_body) = get_ev[0].body() else { panic!() };
    assert_eq!(ev_body.get("response_bytes"), Some(&CValue::Num(11.0)));
    assert!(ev_body.contains_key("response_digest"));
    assert!(!ev_body.contains_key("response_body_b64"), "journal event must NEVER carry raw response body");

    // 4. AC-6: HTTP 302 redirect records `outcome: failed` with zero redirects and zero retries.
    let redir_inv = Invocation::new(
        cid("egress.send@1"),
        json(&format!(r#"{{"artifact":"{}","destination":"redir"}}"#, art_digest.as_str())),
    );
    let view3 = EmptyView(h3);
    let CommandResult::Done { result: Some(CValue::Obj(redir_res)), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view3, roots: &NoRoots }, &redir_inv).unwrap()
    else {
        panic!("expected redirect Done(failed)")
    };
    assert_eq!(redir_res.get("outcome"), Some(&CValue::Str("failed".into())));
    assert_eq!(server.connections.load(Ordering::SeqCst), 4, "302 must not follow redirect or retry");
}

struct FixedHosts(Vec<HostEndpoint>);

impl HandshakeHostsSource for FixedHosts {
    fn load(&self) -> Result<Vec<HostEndpoint>, BusError> {
        Ok(self.0.clone())
    }
}

struct HandshakeProbeHandler {
    allowed: HostEndpoint,
    denied: HostEndpoint,
}

impl Handler for HandshakeProbeHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!("run_extended overrides run")
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        assert!(caps.net_permit().is_none(), "R0 device handshake must NEVER receive NetPermit");
        if caps.dry_run() {
            assert!(caps.handshake_permit().is_none(), "dry_run must NEVER receive HandshakePermit");
            return Ok(HandlerOutcome::with_result(Vec::new(), Some(json(r#"{"ok":true}"#))));
        }
        let permit = caps.handshake_permit().expect("R0 network=device must receive HandshakePermit");
        // Non-allowlisted endpoint fails closed with PermissionDenied before opening any socket.
        let denied_err = connect_host_handshake(permit, self.denied, Duration::from_secs(1)).unwrap_err();
        assert_eq!(denied_err.kind(), std::io::ErrorKind::PermissionDenied);
        // Allowlisted endpoint connects directly and exchanges bounded ping/pong.
        let mut hs = connect_host_handshake(permit, self.allowed, Duration::from_secs(2)).unwrap();
        hs.write_all(b"PING").unwrap();
        let mut buf = [0u8; 4];
        hs.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"PONG");
        Ok(HandlerOutcome::with_result(Vec::new(), Some(json(r#"{"ok":true}"#))))
    }
}

/// AC-9 end-to-end via `Bus::execute`: R0 `network: "device"` handler receives scoped
/// `HandshakePermit` pinned to `HandshakeHostsSource`, connects to allowlisted loopback host
/// through `fid_net::connect_host_handshake`, and fails closed (`PermissionDenied`) on any
/// non-allowlisted target.
#[test]
fn bus_execute_issues_r0_device_handshake_permit_enforced_by_fid_net() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4];
        tcp.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"PING");
        tcp.write_all(b"PONG").unwrap();
    });

    let allowed = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), port).unwrap();
    let denied_port = if port == u16::MAX { 1 } else { port + 1 };
    let denied = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), denied_port).unwrap();

    let def = CommandDef::from_value(json(
        r#"{"id":"driver.probe","major":1,"title":"Probe driver host","description":"R0 device handshake.",
            "params_schema":{"type":"object","additionalProperties":false,"properties":{}},
            "result_schema":{"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}},
            "side_effect":"R0","mcp_projection":"exposed","determinism":"D0","idempotency":"none",
            "fs_effect":"none","undo":"not_undoable","preconditions":[],"effects":[],"algorithms":[],
            "exposure":["cli","gui"],"lifecycle":{"state":"active","since":"2026-11-21"},
            "human_only":false,"network":"device","web":"available","cli_bare":false}"#,
    ))
    .unwrap();

    let dir = TempDir::new("hs");
    let (loc, lock) = ProjectLocation::create(&dir.0.join("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.0.join("alog"), ActivityLogConfig::default(), manifests()));
    let table = Arc::new(
        CommandTable::build(MANIFEST, vec![def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
            .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers.register(def, Box::new(HandshakeProbeHandler { allowed, denied })).unwrap();
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: journal as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_handshake_hosts(Arc::new(FixedHosts(vec![allowed])));

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());
    let ch = TestChannel {
        kind: ChannelKind::Gui,
        identity: id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };
    let view = EmptyView(GENESIS_PREV);
    let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };

    // Dry run gets no permit and opens no socket.
    let mut dry = Invocation::new(cid("driver.probe@1"), json("{}"));
    dry.dry_run = true;
    assert!(matches!(bus.execute(&call, &dry).unwrap(), CommandResult::DryRun { .. }));

    // Real run gets HandshakePermit and completes PING/PONG against allowlisted endpoint.
    let live = Invocation::new(cid("driver.probe@1"), json("{}"));
    let CommandResult::Done { result: Some(res), entry: None, .. } = bus.execute(&call, &live).unwrap() else {
        panic!("expected R0 Done")
    };
    assert_eq!(res, json(r#"{"ok":true}"#));
    srv.join().unwrap();
}
