//! `UNC.MODEL.BIND` on a small project in memory, with the bore model of
//! `fixtures/unc/model/graph/bore_ls.json` (six inputs, the output `d_bore` for `DIM-1` and one that
//! names no characteristic). The command on a real project is in `crates/fid-compose`.
//!
//! AC-1 of the leaf maps one input of a model with two, and REQ-002 refuses an input that is left
//! out. Here every input is mapped, and one that stays as the model has it says `model`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::principal::{
    Channel, ChannelKind, Identity, OsUser, Principal, PrincipalId, PrincipalKind, SessionId, SessionKey, SessionTable,
    UpgradeGrant,
};
use fid_canon::{parse, CValue};
use fid_kci::kci::sha256_digest;
use fid_kunc::model::UncertaintyModel;
use fid_registry::Projection;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use fid_unc::model_bind::*;
use fid_unc::model_store::{AuthorKind, BlobKey, CreateModelEvent, ModelBlobs, ModelStore, RecordedEntry};
use fid_unc::results::{Characteristic, Quantity, ResultFacts, Results, ResultsError};
use std::cell::RefCell;
use std::collections::BTreeMap;

struct TestChannel(ChannelKind, Identity, SessionKey);

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        self.0
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.1.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.2
    }
    fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
        None
    }
}

fn principal(kind: PrincipalKind) -> Principal {
    let (channel, name) = match kind {
        PrincipalKind::Human => (ChannelKind::Gui, "alice"),
        PrincipalKind::Agent => (ChannelKind::Mcp, "helper"),
        _ => (ChannelKind::Cli, "nightly"),
    };
    let mut table = SessionTable::new();
    let mut identity = Identity::new(PrincipalId::new(name).unwrap());
    identity.os_user = Some(OsUser::new(name).unwrap());
    let session = table.open_session(SessionId::new("s").unwrap()).unwrap();
    table.derive_principal(&TestChannel(channel, identity, session)).unwrap()
}

#[derive(Default)]
struct Blobs(RefCell<BTreeMap<Digest, Vec<u8>>>);

impl ModelBlobs for Blobs {
    fn put(&self, bytes: &[u8]) -> Result<BlobKey, String> {
        let address = sha256_digest(bytes);
        self.0.borrow_mut().insert(address, bytes.to_vec());
        Ok(BlobKey { address, size: bytes.len() as u64 })
    }
    fn get(&self, key: &BlobKey) -> Result<Vec<u8>, String> {
        self.0.borrow().get(&key.address).cloned().ok_or_else(|| "not found".to_owned())
    }
}

/// DIM-1 and C-2 are lengths, A-1 an angle, and nobody says what X-1 is.
struct Project;

impl Results for Project {
    fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
        Ok(["A-1", "C-2", "DIM-1", "X-1"].map(str::to_owned).to_vec())
    }
    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        let quantity = match id {
            "DIM-1" | "C-2" => Some(Quantity::Length),
            "A-1" => Some(Quantity::Angle),
            "X-1" => None,
            _ => return Err(ResultsError::CharNotFound),
        };
        Ok(Characteristic {
            id: id.to_owned(),
            quantity,
            dialect: None,
            results: vec![],
            part_unclear: false,
            limits_differ: false,
        })
    }
    fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
        self.result(characteristic)
    }

    fn result(&self, _: &str) -> Result<ResultFacts, ResultsError> {
        Err(ResultsError::ResultNotFound)
    }
}

const INPUTS: [&str; 6] = ["probe_r", "pts_noise", "form", "thermal_strain", "scale_err", "tilt"];

/// The bore model. `free` has only the output `d_bore`, for whatever characteristic it is bound to.
fn model(semver: &str, free: bool) -> UncertaintyModel {
    let text = include_str!("../../../fixtures/unc/model/graph/bore_ls.json")
        .replace("\"1.0.0\",\n  \"inputs\"", &format!("\"{semver}\",\n  \"inputs\""));
    let mut parts = UncertaintyModel::parse(text.as_bytes()).unwrap().parts().clone();
    assert_eq!(parts.semver, semver);
    if free {
        parts.outputs.retain(|o| o.id == "d_bore");
        parts.outputs[0].characteristic = None;
        parts.edges.retain(|e| e.to.node != "fit_residual");
    }
    UncertaintyModel::new(parts).unwrap()
}

#[derive(Default)]
struct Journal {
    entries: Vec<RecordedEntry>,
    kind: Option<PrincipalKind>,
    full: bool,
}

impl ModelBindJournal for Journal {
    fn commit(&mut self, event: &BindingEvent) -> Result<(), String> {
        if self.full {
            return Err("disk full".to_owned());
        }
        self.entries.push(RecordedEntry {
            journal_entry: self.entries.len() as u64 + 1,
            principal_kind: self.kind.unwrap(),
            event: event.to_canonical_bytes().unwrap(),
        });
        Ok(())
    }
}

#[derive(Default)]
struct World {
    models: ModelStore,
    blobs: Blobs,
    bindings: ModelBindings,
    journal: Journal,
    ids: u32,
}

const AGENT_BRANCH: &str = "agent/claude-client/1";

impl World {
    /// Version 1.0.0 is a person's, 1.1.0 an agent's and 2.0.0 the free one of a script.
    fn new() -> World {
        let mut w = World::default();
        for (semver, free, author_kind) in [
            ("1.0.0", false, AuthorKind::Human),
            ("1.1.0", false, AuthorKind::Agent),
            ("2.0.0", true, AuthorKind::Script),
        ] {
            let m = model(semver, free);
            let event = CreateModelEvent {
                name: m.name().to_owned(),
                semver: semver.to_owned(),
                digest: m.digest(),
                blob: w.blobs.put(m.canonical_json()).unwrap(),
                author_kind,
                by: "x".to_owned(),
                branch: if author_kind == AuthorKind::Agent { AGENT_BRANCH } else { "main" }.to_owned(),
                kernel_manifest_digest: Digest::from_bytes([1; 32]),
                kernel_unreleased: false,
            };
            w.models.restore(&event, 1, &w.blobs).unwrap();
        }
        w
    }

    fn on(&mut self, kind: PrincipalKind, branch: &str, command: &str, params: &str) -> Result<CValue, BindError> {
        self.journal.kind = Some(kind);
        let ids = &mut self.ids;
        let mut ctx = BindCtx {
            principal: &principal(kind),
            branch,
            results: &Project,
            models: &self.models,
            blobs: &self.blobs,
            bindings: &mut self.bindings,
            new_id: &mut || {
                *ids += 1;
                Ok(format!("binding-{ids}"))
            },
            journal: &mut self.journal,
        };
        dispatch(&mut ctx, command, &parse(params.as_bytes()).unwrap())
    }

    fn person(&mut self, command: &str, params: &str) -> Result<CValue, BindError> {
        self.on(PrincipalKind::Human, "main", command, params)
    }
}

/// The parameters of a binding, with `first` for `probe_r` and every other input as in the model.
fn bind(semver: &str, chars: &str, first: &str) -> String {
    let map: Vec<String> =
        INPUTS.iter().enumerate().map(|(i, n)| format!("\"{n}:{}\"", if i == 0 { first } else { "model" })).collect();
    format!(r#"{{"model":"um:bore-ls@{semver}","chars":[{chars}],"map":[{}]}}"#, map.join(","))
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let CValue::Str(s) = &o[key] else { panic!("{key}") };
    s
}

fn yes(v: &CValue, key: &str) -> bool {
    matches!(v, CValue::Obj(o) if o[key] == CValue::Bool(true))
}

#[test]
fn ac1_a_model_is_bound_with_its_digest_in_one_event() {
    let mut w = World::new();
    let r = w.person(BIND_MODEL, &bind("1.0.0", "\"DIM-1\"", "DIM-1.value")).unwrap();
    assert_eq!(
        (text(&r, "model"), text(&r, "model_digest")),
        ("um:bore-ls@1.0.0", model("1.0.0", false).digest().as_str())
    );
    assert!(yes(&r, "model_releasable") && !yes(&r, "proposal"));
    let CValue::Obj(o) = &r else { panic!() };
    assert_eq!(o["units_unchecked"], CValue::Arr(vec![]));
    let bound = w.bindings.get("DIM-1").unwrap();
    assert_eq!((bound.id.as_str(), bound.author_kind), ("binding-1", AuthorKind::Human));
    assert_eq!(bound.map["probe_r"], Path::Of("DIM-1".into()));
    assert_eq!(bound.map["tilt"], Path::Model);
    assert_eq!(w.journal.entries.len(), 1);
    assert_eq!(
        w.person(BIND_MODEL, &bind("1.0.0", "\"DIM-1\"", "DIM-1.value")).unwrap_err().code(),
        "binding_unchanged"
    );

    // One event for several characteristics, in an order that is not that of the call.
    let r = w.on(PrincipalKind::Script, "main", BIND_MODEL, &bind("2.0.0", "\"X-1\",\"C-2\"", "value")).unwrap();
    // Nobody says what X-1 is, and nobody who can answer for it connected the inputs.
    let CValue::Obj(o) = &r else { panic!() };
    assert_eq!(o["units_unchecked"], CValue::Arr(vec![CValue::Str("X-1".into())]));
    assert!(yes(&r, "proposal") && w.bindings.get("X-1").unwrap().is_proposal());
    assert_eq!(w.journal.entries.len(), 2);
    assert_eq!(
        (w.bindings.get("C-2").unwrap().id.as_str(), w.bindings.get("X-1").unwrap().id.as_str()),
        ("binding-2", "binding-3")
    );
}

/// A person's model that a script connected is not released: the map may be wrong.
#[test]
fn a_release_needs_a_person_for_the_model_and_for_the_map() {
    let mut w = World::new();
    let params = bind("1.0.0", "\"DIM-1\"", "value");
    w.on(PrincipalKind::Script, "main", BIND_MODEL, &params).unwrap();
    let digest = model("1.0.0", false).digest();
    assert!(w.bindings.releasable(&w.models, &digest));
    assert!(!w.bindings.binding_releasable(&w.models, "DIM-1"));
    w.person(BIND_MODEL, &bind("1.0.0", "\"DIM-1\"", "DIM-1.value")).unwrap();
    assert!(w.bindings.binding_releasable(&w.models, "DIM-1"));
    assert!(!w.bindings.binding_releasable(&w.models, "C-2"));
}

/// REQ-UNC.DEC.DEFAULT-007: a stored statement does not name its binding, so a map that only a script chose
/// could be behind it, also when a person chose another one before or after. It counts again when a person
/// has chosen that map as well.
#[test]
fn people_answer_for_every_map_that_could_be_behind_a_statement() {
    let mut w = World::new();
    let digest = model("1.0.0", false).digest();
    let answered = |w: &World| w.bindings.answers_for(&w.models, "DIM-1", &digest, None);
    let (good, other) = (bind("1.0.0", "\"DIM-1\"", "DIM-1.value"), bind("1.0.0", "\"DIM-1\"", "C-2.value"));
    assert!(!answered(&w), "never bound");
    w.person(BIND_MODEL, &good).unwrap();
    assert!(answered(&w) && !w.bindings.answers_for(&w.models, "C-2", &digest, None));
    w.on(PrincipalKind::Script, "main", BIND_MODEL, &other).unwrap();
    assert!(!answered(&w));
    w.person(BIND_MODEL, &good).unwrap();
    assert!(!answered(&w), "the map of the script was in force once");
    w.person(BIND_MODEL, &other).unwrap();
    assert!(answered(&w));
    // A statement that names its binding is asked for that one only.
    let named = |w: &World, id: &str| w.bindings.answers_for(&w.models, "DIM-1", &digest, Some(id));
    let ids: Vec<String> = w.bindings.history("DIM-1").iter().map(|b| b.id.clone()).collect();
    assert!(ids.len() == 4 && ids.iter().all(|id| named(&w, id)) && !named(&w, "unknown"));
    let third = bind("1.0.0", "\"DIM-1\"", "model");
    w.on(PrincipalKind::Script, "main", BIND_MODEL, &third).unwrap();
    let last = w.bindings.get("DIM-1").unwrap().id.clone();
    assert!(!answered(&w) && !named(&w, &last) && ids.iter().all(|id| named(&w, id)));
    // The model of an agent needs its own answer.
    w.person(BIND_MODEL, &bind("1.1.0", "\"DIM-1\"", "DIM-1.value")).unwrap();
    assert!(!w.bindings.answers_for(&w.models, "DIM-1", &model("1.1.0", false).digest(), None));
}

#[test]
fn ac2_what_does_not_fit_commits_nothing() {
    let mut w = World::new();
    let good = bind("1.0.0", "\"DIM-1\"", "value");
    let one = |from: &str, to: &str| {
        assert!(good.contains(from), "{from}");
        good.replacen(from, to, 1)
    };
    for (params, code, says) in [
        (one(",\"thermal_strain:model\"", ""), "input_unmapped", "--map thermal_strain:model"),
        (one("tilt:model", "tilt:model\",\"wind:model"), "input_unknown", "wind"),
        (one("tilt:model", "tilt:model\",\"tilt:value"), "bad_params", "twice"),
        (one("tilt:model", "tilt:4 um"), "bad_params", ""),
        (one("tilt:model", "tilt"), "bad_params", ""),
        (one("1.0.0", "1.0.9"), "model_not_valid", "1.0.9"),
        (one("1.0.0", &format!("1.0.0#{}", Digest::from_bytes([9; 32]))), "digest_mismatch", ""),
        (one("DIM-1", "C-9"), "char_not_found", ""),
        (one("probe_r:value", "probe_r:C-9.value"), "char_not_found", ""),
        (one("\"DIM-1\"", "\"DIM-1\",\"DIM-1\""), "bad_params", "twice"),
        (one("\"DIM-1\"", ""), "bad_params", ""),
        (one("\"chars\"", "\"by\":\"bob\",\"chars\""), "bad_params", ""),
        // An angle for a radius, a diameter for an angle, and a model with two outputs for C-2.
        (one("probe_r:value", "probe_r:A-1.value"), "quantity_mismatch", "probe_r"),
        (bind("2.0.0", "\"A-1\"", "model"), "quantity_mismatch", "d_bore"),
        (bind("1.0.0", "\"C-2\"", "value"), "output_unclear", "C-2"),
        // One measured value for two inputs, however it is named.
        (one("pts_noise:model", "pts_noise:value"), "value_used_twice", "pts_noise"),
        (one("pts_noise:model", "pts_noise:DIM-1.value"), "value_used_twice", "pts_noise"),
        (
            good.replace("probe_r:value", "probe_r:C-2.value").replace("pts_noise:model", "pts_noise:C-2.value"),
            "value_used_twice",
            "",
        ),
        // C-2 would be evaluated with the value of X-1.
        (bind("2.0.0", "\"C-2\",\"X-1\"", "X-1.value"), "bad_params", "each"),
    ] {
        let e = w.person(BIND_MODEL, &params).unwrap_err();
        assert_eq!(e.code(), code, "{params}: {e}");
        assert!(e.to_string().contains(says), "{e}");
    }
    w.journal.full = true;
    assert_eq!(w.person(BIND_MODEL, &good).unwrap_err().code(), "journal_failed");
    assert!(w.journal.entries.is_empty());
    assert_eq!(w.bindings, ModelBindings::default());
}

#[test]
fn ac3_ac4_a_proposal_waits_for_its_adoption_and_exactly_its_digest() {
    let mut w = World::new();
    let digest = |v: &str, free| model(v, free).digest();
    let adopt = |v: &str, d: Digest| format!(r#"{{"model":"um:bore-ls@{v}#{d}"}}"#);
    for (semver, free, chars) in [("1.1.0", false, "\"DIM-1\""), ("2.0.0", true, "\"C-2\"")] {
        let d = digest(semver, free);
        assert!(!w.bindings.releasable(&w.models, &d));
        assert!(!yes(&w.person(BIND_MODEL, &bind(semver, chars, "value")).unwrap(), "model_releasable"));
        // An agent and a script may adopt, and are named (D-072). Each in a project of its own.
        for (kind, branch) in [(PrincipalKind::Agent, AGENT_BRANCH), (PrincipalKind::Script, "main")] {
            let mut own = World::new();
            let r = own.on(kind, branch, ADOPT_MODEL, &adopt(semver, d)).unwrap();
            assert_eq!(text(&r, "adopted_by_kind"), kind.as_str());
            assert!(own.bindings.releasable(&own.models, &d));
            let run = |entries: &[RecordedEntry]| replay(&ModelBindings::default(), &own.models, &own.blobs, entries).0;
            assert_eq!(run(&own.journal.entries), ReplayOutcome::Identical);
            let mut entries = own.journal.entries.clone();
            let event = String::from_utf8(entries[0].event.clone()).unwrap();
            let named = format!(r#""author_kind":"{}","#, kind.as_str());
            assert!(event.contains(&named), "{event}");
            entries[0].event = event.replace(&named, "").into_bytes();
            assert_eq!(run(&entries), ReplayOutcome::Divergent, "it says that a person adopted");
        }
        // Without the digest nobody knows what was read, and another one is another model.
        let bare = format!(r#"{{"model":"um:bore-ls@{semver}"}}"#);
        assert_eq!(w.person(ADOPT_MODEL, &bare).unwrap_err().code(), "bad_params");
        let other = adopt(semver, digest("1.0.0", false));
        assert_eq!(w.person(ADOPT_MODEL, &other).unwrap_err().code(), "digest_mismatch");
        assert!(!w.bindings.releasable(&w.models, &d));
        assert_eq!(text(&w.person(ADOPT_MODEL, &adopt(semver, d)).unwrap(), "adopted_by"), "alice");
        assert!(w.bindings.releasable(&w.models, &d));
        assert_eq!(w.person(ADOPT_MODEL, &adopt(semver, d)).unwrap_err().code(), "not_a_proposal");
    }
    let person = digest("1.0.0", false);
    assert!(w.bindings.releasable(&w.models, &person));
    assert_eq!(w.person(ADOPT_MODEL, &adopt("1.0.0", person)).unwrap_err().code(), "not_a_proposal");
    assert!(!w.bindings.releasable(&w.models, &Digest::from_bytes([3; 32])));
    for def in command_defs() {
        assert_eq!(def.mcp_projection, Projection::Exposed, "{}", def.id);
        assert!(!def.human_only);
    }
}

/// D-072: a binding by an agent or a script is answered for with `adopt`, by them too, and the same again is only
/// a change when somebody answers for it now.
#[test]
fn a_binding_is_answered_for_with_adopt() {
    for (kind, branch) in [(PrincipalKind::Agent, AGENT_BRANCH), (PrincipalKind::Script, "main")] {
        let mut w = World::new();
        let params = bind("1.0.0", "\"DIM-1\"", "value");
        let with = format!(r#"{},"adopt":true}}"#, params.trim_end().strip_suffix('}').unwrap());
        assert!(yes(&w.on(kind, branch, BIND_MODEL, &params).unwrap(), "proposal"));
        assert!(!w.bindings.binding_releasable(&w.models, "DIM-1"));
        assert_eq!(w.on(kind, branch, BIND_MODEL, &params).unwrap_err().code(), "binding_unchanged");
        assert!(!yes(&w.on(kind, branch, BIND_MODEL, &with).unwrap(), "proposal"));
        assert!(w.bindings.binding_releasable(&w.models, "DIM-1"));
        assert_eq!(w.bindings.get("DIM-1").unwrap().author_kind.as_str(), kind.as_str());
        assert_eq!(w.on(kind, branch, BIND_MODEL, &with).unwrap_err().code(), "binding_unchanged");
        let (outcome, state) = replay(&ModelBindings::default(), &w.models, &w.blobs, &w.journal.entries);
        assert_eq!((outcome, &state), (ReplayOutcome::Identical, &w.bindings));
    }
    // A person answers without a word, and the event does not say `adopted`.
    let mut w = World::new();
    w.on(PrincipalKind::Script, "main", BIND_MODEL, &bind("1.0.0", "\"DIM-1\"", "value")).unwrap();
    assert!(!yes(&w.person(BIND_MODEL, &bind("1.0.0", "\"DIM-1\"", "value")).unwrap(), "proposal"));
    assert!(w.journal.entries.iter().all(|e| !String::from_utf8_lossy(&e.event).contains("adopted")));
}

/// An agent writes to its agent branch and nowhere else, everybody else never there (CONSTITUTION §3).
#[test]
fn an_agent_binds_on_its_own_branch_only() {
    let mut w = World::new();
    let params = bind("1.0.0", "\"DIM-1\"", "value");
    for (kind, branch) in
        [(PrincipalKind::Agent, "main"), (PrincipalKind::Script, AGENT_BRANCH), (PrincipalKind::Human, AGENT_BRANCH)]
    {
        assert_eq!(w.on(kind, branch, BIND_MODEL, &params).unwrap_err().code(), "policy_refused", "{kind:?} {branch}");
    }
    assert!(w.journal.entries.is_empty());
    w.on(PrincipalKind::Agent, AGENT_BRANCH, BIND_MODEL, &params).unwrap();
    assert_eq!(w.bindings.get("DIM-1").unwrap().author_kind, AuthorKind::Agent);
}

/// AC-5 as far as bindings go: the old one stays as it was. No command computes a result under a
/// binding yet.
#[test]
fn ac5_ac6_a_new_binding_keeps_the_old_one_and_everything_replays() {
    let mut w = World::new();
    w.person(BIND_MODEL, &bind("1.0.0", "\"DIM-1\"", "value")).unwrap();
    let before = w.bindings.get("DIM-1").unwrap().clone();
    w.person(BIND_MODEL, &bind("1.1.0", "\"DIM-1\"", "value")).unwrap();
    let agents = model("1.1.0", false).digest();
    w.person(ADOPT_MODEL, &format!(r#"{{"model":"um:bore-ls@1.1.0#{agents}"}}"#)).unwrap();
    assert_eq!(w.bindings.history("DIM-1").len(), 2);
    assert_eq!(w.bindings.history("DIM-1")[0], before);
    assert_eq!(before.model, model("1.0.0", false).model_ref());

    let start = ModelBindings::default();
    let run = |entries: &[RecordedEntry]| replay(&start, &w.models, &w.blobs, entries);
    let (outcome, state) = run(&w.journal.entries);
    assert_eq!((outcome, &state), (ReplayOutcome::Identical, &w.bindings));
    let with = |i: usize, from: &str, to: &str| {
        let mut entries = w.journal.entries.clone();
        let text = String::from_utf8(entries[i].event.clone()).unwrap();
        assert!(text.contains(from), "{from}: {text}");
        entries[i].event = text.replacen(from, to, 1).into_bytes();
        run(&entries).0
    };
    assert_eq!(with(0, r#","tilt":"model""#, ""), ReplayOutcome::Divergent);
    // The model has no output for C-2.
    assert_eq!(with(0, r#""characteristic":"DIM-1""#, r#""characteristic":"C-2""#), ReplayOutcome::Divergent);
    assert_eq!(with(0, r#""author_kind":"human""#, r#""author_kind":"agent""#), ReplayOutcome::Divergent);
    assert_eq!(with(0, r#""branch":"main""#, r#""branch":"agent/claude-client/1""#), ReplayOutcome::Divergent);
    assert_eq!(with(1, "binding-2", "binding-1"), ReplayOutcome::Divergent);
    assert_eq!(with(2, "1.1.0", "1.0.0"), ReplayOutcome::Divergent);
    let mut entries = w.journal.entries.clone();
    entries[2].principal_kind = PrincipalKind::Agent;
    assert_eq!(run(&entries).0, ReplayOutcome::Divergent);
}

/// The most a call may ask for: 10 000 inputs for 10 000 characteristics. The bindings share their map,
/// so this is 10 000 entries and not 100 000 000.
#[test]
fn the_largest_binding_stays_small() {
    let mut parts = model("2.0.0", true).parts().clone();
    let (input, edge) =
        (parts.inputs[0].clone(), parts.edges.iter().find(|e| e.from.node == parts.inputs[0].id).unwrap().clone());
    for i in 0..9_994 {
        let mut one = input.clone();
        one.id = format!("extra_{i:05}");
        let mut e = edge.clone();
        e.from.node = one.id.clone();
        parts.inputs.push(one);
        parts.edges.push(e);
    }
    parts.semver = "3.0.0".to_owned();
    let Ok(large) = UncertaintyModel::new(parts) else { panic!("the schema has a lower limit now") };
    let mut w = World::new();
    let event = CreateModelEvent {
        name: large.name().to_owned(),
        semver: "3.0.0".to_owned(),
        digest: large.digest(),
        blob: w.blobs.put(large.canonical_json()).unwrap(),
        author_kind: AuthorKind::Human,
        by: "x".to_owned(),
        branch: "main".to_owned(),
        kernel_manifest_digest: Digest::from_bytes([1; 32]),
        kernel_unreleased: false,
    };
    w.models.restore(&event, 1, &w.blobs).unwrap();
    let map: BTreeMap<String, Path> = large.inputs().iter().map(|i| (i.id.clone(), Path::Model)).collect();
    assert_eq!(map.len(), 10_000);
    let event = BindingEvent::Bind {
        bindings: (0..10_000).map(|i| (format!("C-{i}"), format!("b-{i}"))).collect(),
        model: large.model_ref(),
        map,
        author_kind: AuthorKind::Human,
        adopted: false,
        by: "alice".to_owned(),
        branch: "main".to_owned(),
    };
    w.bindings.restore(&event, &w.models, &w.blobs).unwrap();
    let of = |c: &str| std::sync::Arc::clone(&w.bindings.get(c).unwrap().map);
    assert!(std::sync::Arc::ptr_eq(&of("C-0"), &of("C-9999")));
}

/// No result is a temperature, whether or not the project says what the characteristic is.
#[test]
fn a_temperature_is_never_the_value_of_a_result() {
    use fid_kunc::dist::{Distribution, Quantity as Q, UnitCode};
    let mut w = World::new();
    let mut parts = model("2.0.0", true).parts().clone();
    parts.semver = "4.0.0".to_owned();
    let i = parts.inputs.iter().position(|i| i.id == "tilt").unwrap();
    parts.inputs[i].unit = UnitCode::Kelvin;
    parts.inputs[i].quantity_kind = "temperature".to_owned();
    let k = |x| Q::new(x, UnitCode::Kelvin);
    parts.inputs[i].distribution = Distribution::normal(k(293.15), k(0.1)).unwrap();
    let m = UncertaintyModel::new(parts).unwrap();
    let event = CreateModelEvent {
        name: m.name().to_owned(),
        semver: "4.0.0".to_owned(),
        digest: m.digest(),
        blob: w.blobs.put(m.canonical_json()).unwrap(),
        author_kind: AuthorKind::Human,
        by: "x".to_owned(),
        branch: "main".to_owned(),
        kernel_manifest_digest: Digest::from_bytes([1; 32]),
        kernel_unreleased: false,
    };
    w.models.restore(&event, 1, &w.blobs).unwrap();
    let good = bind("4.0.0", "\"X-1\"", "value");
    let e = w.person(BIND_MODEL, &good.replace("tilt:model", "tilt:value")).unwrap_err();
    assert_eq!(e, BindError::QuantityMismatch { node: "tilt".into() });
    w.person(BIND_MODEL, &good).unwrap();
}

/// Results of two parts whose plans both have a characteristic DIM-1, and one whose ID is so long that
/// no event could name it with its plan.
#[test]
fn an_input_never_comes_from_another_plan() {
    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    struct Plans;
    impl Results for Plans {
        fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
            Ok(vec![])
        }
        fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
            // As a host does: the answer has the plan, whatever the call said.
            let id = if id.contains('/') { id.to_owned() } else { format!("{B}/{id}") };
            Ok(Characteristic {
                id,
                quantity: Some(Quantity::Length),
                dialect: None,
                results: vec![],
                part_unclear: false,
                limits_differ: false,
            })
        }
        fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
            self.result(characteristic)
        }

        fn result(&self, _: &str) -> Result<ResultFacts, ResultsError> {
            Err(ResultsError::ResultNotFound)
        }
    }
    let mut w = World::new();
    w.journal.kind = Some(PrincipalKind::Human);
    let mut n = 0;
    let mut run = |chars: &str, first: &str| {
        let mut ctx = BindCtx {
            principal: &principal(PrincipalKind::Human),
            branch: "main",
            results: &Plans,
            models: &w.models,
            blobs: &w.blobs,
            bindings: &mut w.bindings,
            new_id: &mut || {
                n += 1;
                Ok(format!("b-{n}"))
            },
            journal: &mut w.journal,
        };
        dispatch(&mut ctx, BIND_MODEL, &parse(bind("2.0.0", chars, first).as_bytes()).unwrap())
    };
    for (chars, first) in [
        (format!("\"{A}/DIM-1\""), "C-2.value".to_owned()),
        (format!("\"{A}/DIM-1\""), format!("{B}/DIM-1.value")),
        (format!("\"{A}/DIM-1\",\"{B}/DIM-1\""), format!("{A}/C-2.value")),
    ] {
        let e = run(&chars, &first).unwrap_err();
        assert!(e.to_string().contains("another plan"), "{chars} {first}: {e}");
    }
    let long = "x".repeat(300);
    assert_eq!(run(&format!("\"{B}/DIM-1\""), &format!("{long}.value")).unwrap_err().code(), "bad_params");
    run(&format!("\"{A}/DIM-1\""), &format!("{A}/C-2.value")).unwrap();
    assert_eq!(w.journal.entries.len(), 1);
    assert!(BindingEvent::from_canonical_bytes(&w.journal.entries[0].event).is_ok());
    assert!(w.bindings.get(&format!("{A}/DIM-1")).is_some() && w.bindings.get("DIM-1").is_none());
}
