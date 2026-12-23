//! Acceptance tests of spec node `AUTO.CLI.GATE`, through `dispatch::run` against a fake bus
//! that records what reaches it. Input: `fixtures/manifest/cli-gate.json`, one command of every
//! class, and `cli-dispatch.json`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::time::Duration;

use fid_canon::{parse, CValue};
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::{run, Channel, ChannelKind, Dispatch, TargetKind, TargetTransport};
use fid_cli::gate::{Hint, PreSend};
use fid_cli::tree::{emit, parse_tree, CliTree};
use fid_cli::ExitCode;
use fid_surface::jobs::{uuid_v7, BusEvent, BusRequest, BusTransport, CountingKeySource, ManualClock, SendError};
use fid_surface::roots::PrincipalKind;
use fid_surface::{project, Envelope, ErrorCode, Outcome};
use fid_types::SideEffect;

fn tree(manifest: &str) -> CliTree {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest").join(manifest);
    parse_tree(&emit(&project(&std::fs::read(file).unwrap()).unwrap()).unwrap().bytes).unwrap()
}

/// Answers a dry run with `dry_run` and any other call with `committed`, as the bus does.
struct FakeBus {
    principal: PrincipalKind,
    sent: Vec<BusRequest>,
    inbox: VecDeque<BusEvent>,
    /// Commits whatever it is asked.
    broken: bool,
}

impl BusTransport for FakeBus {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        self.sent.push(r.clone());
        let (key, job) = (r.key, uuid_v7(0x0191_0000_0000, 1));
        let id = r.command.as_str();
        let envelope = if r.dry_run && !self.broken {
            let result = Some(CValue::Obj(BTreeMap::from([("events".to_string(), CValue::Arr(vec![]))])));
            Envelope { result, ..Envelope::bare(id, Outcome::DryRun) }
        } else {
            let hash = format!("sha256:{}", "01".repeat(32));
            Envelope { journal_entry_hash: Some(hash), ..Envelope::bare(id, Outcome::Committed) }
        };
        self.inbox.push_back(BusEvent::Accepted { key, job });
        self.inbox.push_back(BusEvent::Finished { key, job, envelope: Box::new(envelope) });
        Ok(())
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.inbox.pop_front()
    }
}

impl TargetTransport for FakeBus {
    fn kind(&self) -> TargetKind {
        TargetKind::None
    }

    fn channel(&self) -> Channel {
        Channel { kind: ChannelKind::Cli, identity: "user-a".to_string(), session: "cli#1".to_string() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        self.principal
    }
}

struct NoFiles;

impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}

/// Runs `fid demo <args> --json`; the exit code, the envelope and the requests the bus got.
fn fid(manifest: &str, principal: PrincipalKind, args: &[&str], broken: bool) -> (ExitCode, Envelope, Vec<BusRequest>) {
    words(manifest, principal, &[&["demo"], args].concat(), broken)
}

/// The same for `fid <args> --json`.
fn words(
    manifest: &str,
    principal: PrincipalKind,
    args: &[&str],
    broken: bool,
) -> (ExitCode, Envelope, Vec<BusRequest>) {
    let argv: Vec<String> = args.iter().chain(&["--json"]).map(|a| (*a).to_string()).collect();
    let mut bus = FakeBus { principal, sent: vec![], inbox: VecDeque::new(), broken };
    let mut parser = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let tree = tree(manifest);
    let d =
        Dispatch { tree: &tree, version: "0.0.1", args: &mut parser, gate: &PreSend, timeout: Duration::from_secs(5) };
    let (mut out, mut err) = (vec![], vec![]);
    let keys = CountingKeySource::new(0x0190_0000_0000);
    let exit = run(d, &argv, &mut bus, ManualClock::new(), keys, &mut (), &mut out, &mut err);
    assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
    (exit, Envelope::decode(out.strip_suffix(b"\n").unwrap()).unwrap(), bus.sent)
}

fn gate(principal: PrincipalKind, args: &[&str]) -> (ExitCode, Envelope, usize) {
    let (exit, envelope, sent) = fid("cli-gate.json", principal, args, false);
    (exit, envelope, sent.len())
}

#[test]
fn ac1_a_dry_run_is_sent_as_one() {
    let set = ["set-offset", "--offset", "1mm"];
    let script = PrincipalKind::Script;
    let (exit, envelope, sent) = fid("cli-dispatch.json", script, &[&set[..], &["--dry-run"]].concat(), false);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::DryRun));
    assert_eq!(envelope.journal_entry_hash, None);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].dry_run);
    assert_eq!(sent[0].params, parse(br#"{"offset":{"unit":"mm","value":"1"}}"#).unwrap());

    let (_, envelope, sent) = fid("cli-dispatch.json", script, &set, false);
    assert_eq!((envelope.outcome, sent.len(), sent[0].dry_run), (Outcome::Committed, 1, false));

    // As the value of another flag it still counts, so nobody who typed it gets a real run.
    let all = ["set-offset", "--offset", "1mm", "--label", "--dry-run"];
    let (_, _, sent) = fid("cli-dispatch.json", script, &all, false);
    assert_eq!((sent.len(), sent[0].dry_run), (1, true));

    // What the bus says it did is shown, also when it should not have done it.
    let (_, envelope, sent) = fid("cli-dispatch.json", script, &[&set[..], &["--dry-run"]].concat(), true);
    assert!(sent[0].dry_run);
    assert_eq!(envelope.outcome, Outcome::Committed);
}

/// The whole table, for every class and principal kind: which class may be sent at all, which as a
/// dry run, and what is said about the others.
#[test]
fn ac2_to_ac4_every_class() {
    use SideEffect as C;
    let table = [
        (C::R0, None, false),
        (C::R1, None, false),
        (C::W1, None, true),
        (C::W2, None, true),
        (C::W3, None, true),
        (C::X1, None, true),
        (C::I1, None, false),
        (C::D1, None, false),
        (C::M1, Some(("approval_station", "approval station")), false),
        (C::S1, Some(("out_of_band_signing", "out-of-band signing path")), false),
        // The class alone closes nothing (D-072): `ac3_the_administrators_settings`.
        (C::A0, None, false),
    ];
    assert_eq!(table.len(), SideEffect::ALL.len());
    for (class, place, dry) in table {
        let verb = format!("run-{}", class.as_str().to_lowercase());
        for &principal in PrincipalKind::ALL {
            for dry_run in [false, true] {
                let args = if dry_run { vec![verb.as_str(), "--dry-run"] } else { vec![verb.as_str()] };
                let at = format!("{class:?} {principal} {dry_run}");
                let (exit, envelope, sent) = gate(principal, &args);
                let error = envelope.error.as_ref();
                match place {
                    Some((hint, words)) => {
                        assert_eq!((exit, sent), (ExitCode::PolicyRefused, 0), "{at}");
                        let error = error.unwrap();
                        assert_eq!(error.code, ErrorCode::PolicyRefused, "{at}");
                        assert!(error.message.contains(words), "{at}: {}", error.message);
                        let details = parse(format!(r#"{{"hint":"{hint}"}}"#).as_bytes()).unwrap();
                        assert_eq!(error.details, Some(details), "{at}");
                    }
                    None if dry_run && !dry => {
                        assert_eq!((exit, sent), (ExitCode::Usage, 0), "{at}");
                        assert_eq!(error.unwrap().code, ErrorCode::DryRunUnsupported, "{at}");
                    }
                    None => {
                        assert_eq!((exit, sent), (ExitCode::Success, 1), "{at}");
                        let want = if dry_run { Outcome::DryRun } else { Outcome::Committed };
                        assert_eq!(envelope.outcome, want, "{at}");
                    }
                }
            }
        }
    }
    let hints: Vec<_> = SideEffect::ALL.iter().filter_map(|c| Hint::of(*c, false)).map(Hint::code).collect();
    assert_eq!(hints, ["approval_station", "out_of_band_signing"]);
}

/// What the administrator decides: absent for everybody but a person, as if it did not exist, and a person is told
/// where it is done.
#[test]
fn ac3_the_administrators_settings() {
    let of = |c: &SideEffect| Hint::of(*c, true).map(Hint::code);
    let hints: Vec<_> = SideEffect::ALL.iter().filter_map(of).collect();
    assert_eq!(hints, ["approval_station", "out_of_band_signing", "admin_settings"]);
    for &principal in PrincipalKind::ALL {
        for argv in [["settings", "set-admin-value"], ["settings", "set-roots"]] {
            let (exit, envelope, sent) = words("roots-config.json", principal, &argv, false);
            assert_eq!(sent.len(), 0, "{principal} {argv:?}");
            let error = envelope.error.unwrap();
            if principal == PrincipalKind::Human {
                assert_eq!((exit, error.code), (ExitCode::PolicyRefused, ErrorCode::PolicyRefused));
                assert!(error.message.contains("settings page"), "{}", error.message);
            } else {
                assert_eq!(exit, ExitCode::Usage, "{principal} {argv:?}");
                assert!(!error.message.contains("settings page"), "{principal}: {}", error.message);
            }
        }
    }
}

#[test]
fn ac5_a_raw_path_is_for_a_person_only() {
    let raw = ["read-file", "--file", "C:/parts/a.stl"];
    for &principal in PrincipalKind::ALL {
        let (exit, envelope, sent) = gate(principal, &raw);
        if principal == PrincipalKind::Human {
            assert_eq!((exit, sent), (ExitCode::Success, 1));
        } else {
            assert_eq!((exit, sent), (ExitCode::PolicyRefused, 0), "{principal}");
            assert_eq!(envelope.error.unwrap().code, ErrorCode::RawPathRefused, "{principal}");
        }
        // A handle, and a path in a parameter that is not a path, are for everybody.
        for args in [["read-file", "--file", "root:in/a.stl"], ["read-file", "--label", "C:/parts/a.stl"]] {
            let (exit, _, sent) = gate(principal, &args);
            assert_eq!((exit, sent), (ExitCode::Success, 1), "{principal} {args:?}");
        }
        // Nobody can check a path that the declaration hides below the top level.
        let (exit, envelope, sent) = gate(principal, &["read-nested"]);
        assert_eq!((exit, sent), (ExitCode::Internal, 0), "{principal}");
        assert!(envelope.error.unwrap().message.starts_with("nested_path_like"), "{principal}");
    }
}
