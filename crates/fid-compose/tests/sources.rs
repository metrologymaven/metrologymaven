//! AC-1 and AC-2 of spec node AUTO.SURF.COMPOSE: the handler sources mirror the registry
//! sources, and every manifest major has exactly one handler or one `UNWIRED` entry.
//! Expected values are hand-labelled from the leaf.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::parse;
use fid_compose::{coverage, unwired_list, Composition, HANDLER_SOURCES, UNWIRED};
use fid_journal::branch::Branches;
use fid_journal::diff::{BranchDiff, DiffError, DiffOptions};
use fid_journal::undo::{UndoError, UndoTree};
use fid_journal::verify::{ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport};
use fid_registry::CommandDef;
use std::collections::{BTreeMap, BTreeSet};

fn demo_def(id: &str, major: u32) -> CommandDef {
    let json = format!(
        r#"{{"id":"{id}","major":{major},"title":"Demo","description":"A test-only command.",
"params_schema":{{"type":"object","additionalProperties":false,"properties":{{}}}},
"result_schema":{{"type":"object"}},"side_effect":"R0","mcp_projection":"exposed","determinism":"D0",
"idempotency":"none","fs_effect":"none","undo":"not_undoable","preconditions":[],"effects":[],
"algorithms":[],"exposure":["cli","gui","mcp"],"human_only":false,"network":"none","cli_bare":false,
"lifecycle":{{"state":"active","since":"2026-11-25"}},"web":"available"}}"#
    );
    CommandDef::from_value(parse(json.as_bytes()).unwrap()).unwrap()
}

fn workspace_defs() -> Vec<CommandDef> {
    fid_compose::workspace_defs().unwrap()
}

fn composition(defs: Vec<CommandDef>, unwired: Vec<(String, String)>) -> Composition {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    Composition::new(defs, catalogue, HANDLER_SOURCES.to_vec(), unwired).unwrap()
}

/// AC-1: `HANDLER_SOURCES` and `fid_registry_build::SOURCES` name the same crates in the same
/// order.
#[test]
fn ac1_handler_sources_mirror_registry_sources() {
    let ours: Vec<&str> = HANDLER_SOURCES.iter().map(|s| s.krate).collect();
    let registry: Vec<&str> = fid_registry_build::SOURCES.iter().map(|s| s.krate).collect();
    assert_eq!(ours, registry);
}

/// AC-2: every major of the workspace manifest has exactly one handler or one `UNWIRED`
/// entry, and no `UNWIRED` entry has a handler. On failure the test prints the `UNWIRED` list
/// the manifest needs.
#[test]
fn ac2_every_major_is_wired_or_listed() {
    let comp = Composition::workspace().unwrap();
    let findings = comp.coverage().unwrap();
    if !findings.is_empty() {
        let wired = comp.wired().unwrap();
        let mut krate = BTreeMap::new();
        for s in &fid_registry_build::SOURCES {
            for d in (s.defs)().unwrap() {
                krate.insert(format!("{}@{}", d.id, d.major), s.krate);
            }
        }
        eprintln!("UNWIRED the manifest needs:");
        for id in comp.majors().iter().filter(|id| !wired.contains(*id)) {
            eprintln!("    (\"{id}\", \"no handler in {}\"),", krate.get(id).copied().unwrap_or("?"));
        }
    }
    assert!(findings.is_empty(), "{findings:#?}");
    // The first wired handlers of the leaf's Design.
    let wired = comp.wired().unwrap();
    for id in ["project.list_elements@1", "project.describe_element@1"] {
        assert!(wired.contains(id), "{id} is not wired");
    }
    for def in fid_geo_cmd::ooc_cmds::command_defs()
        .unwrap()
        .into_iter()
        .chain(fid_scan_cmd::command_defs().unwrap())
        .chain(fid_overlay::cmap::spec::command_defs().unwrap())
        .chain(fid_scan_preview::command_defs().unwrap())
    {
        let id = format!("{}@{}", def.id, def.major);
        assert!(wired.contains(&id), "{id} is not wired");
    }
    // UNWIRED is sorted, has a reason for each entry, and every reason has one of the two forms.
    for (id, reason) in UNWIRED {
        assert!(
            reason.starts_with("no handler in ") || (reason.starts_with("no ") && reason.ends_with(" adapter yet")),
            "{id}: {reason}"
        );
    }
    let ids: Vec<&str> = UNWIRED.iter().map(|(id, _)| *id).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(ids, sorted);
}

/// AC-2 (error path): a test-only source adds `demo.unwired@1` with no handler and no
/// `UNWIRED` entry; the coverage check fails naming it.
#[test]
fn ac2_a_major_with_no_handler_and_no_entry_fails() {
    let mut defs = workspace_defs();
    defs.push(demo_def("demo.unwired", 1));
    let findings = composition(defs, unwired_list()).coverage().unwrap();
    assert_eq!(findings, vec!["demo.unwired@1: no handler and no UNWIRED entry".to_string()]);
}

struct NoHistory;

impl fid_inbox::EntrySource for NoHistory {
    fn visit(
        &self,
        _: &mut dyn FnMut(fid_journal::VerifiedEntry) -> Result<(), fid_bus::error::BusError>,
    ) -> Result<(), fid_bus::error::BusError> {
        Ok(())
    }
}
impl fid_journal_cmd::BranchSource for NoHistory {
    fn branches(&self) -> Result<Branches, fid_bus::error::BusError> {
        Ok(Branches::default())
    }

    fn is_head(&self, _: &fid_types::Digest) -> Result<bool, fid_bus::error::BusError> {
        Ok(false)
    }
}

impl fid_journal_cmd::UndoSource for NoHistory {
    fn tree(&self) -> Result<UndoTree, UndoError> {
        Ok(UndoTree::new())
    }

    fn default_branch(&self, _: &fid_bus::handler::HandlerCtx) -> Result<String, String> {
        Ok("main".to_string())
    }
}

impl fid_journal_cmd::EraseSource for NoHistory {
    fn references(&self, _: &fid_types::Digest) -> Result<Vec<(String, bool)>, fid_bus::error::BusError> {
        Ok(Vec::new())
    }

    fn entries(&self, _: &mut fid_journal_cmd::Visit<'_>) -> Result<(), fid_bus::error::BusError> {
        Ok(())
    }

    fn is_part(&self, _: &fid_types::Digest, _: &dyn Fn() -> bool) -> Result<bool, fid_bus::error::BusError> {
        Ok(false)
    }

    fn stored(&self, _: &fid_types::Digest) -> Result<bool, fid_bus::error::BusError> {
        Ok(false)
    }

    fn remove(&self, _: &fid_types::Digest) -> Result<(), fid_bus::error::BusError> {
        Ok(())
    }
}

impl fid_journal_cmd::HistorySource for NoHistory {
    fn verify(&self, _: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        Err(ReadError::Cancelled)
    }

    fn list(&self, _: &ListQuery) -> Result<ListPage, ReadError> {
        Err(ReadError::Cancelled)
    }
}

impl fid_journal_cmd::DiffSource for NoHistory {
    fn diff(&self, _: &Branches, _: &str, _: &str, _: &DiffOptions) -> Result<BranchDiff, DiffError> {
        Err(DiffError::Cancelled)
    }
}

/// AC-2 (error path): an `UNWIRED` entry for `project.list_elements@1`, which has a handler;
/// the coverage check fails naming it.
#[test]
fn ac2_an_unwired_entry_with_a_handler_fails() {
    let mut unwired = unwired_list();
    unwired.push(("project.list_elements@1".to_string(), "no handler in fid-project-cmd".to_string()));
    unwired.sort();
    let comp = composition(workspace_defs(), unwired);
    let findings = comp.coverage().unwrap();
    assert_eq!(findings, vec!["project.list_elements@1: UNWIRED entry has a handler".to_string()]);
    // Composing that project bus fails closed too: two handlers for one major.
    let parts = fid_compose::ProjectParts {
        revisions: None,
        scan: None,
        tree: None,
        namespace: fid_project::Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0002),
        geometry: std::sync::Arc::new(fid_geo_cmd::geometry::bus::GeometryState::new(fid_project::Uuid::from_u128(
            0x0190_0000_0000_4000_8000_0000_0000_0002,
        ))),
        ids: std::sync::Arc::new(std::sync::Mutex::new(fid_project::id::SystemSource)),
        branch: "main".to_string(),
        branches: std::sync::Arc::new(NoHistory),
        diffs: std::sync::Arc::new(NoHistory),
        history: std::sync::Arc::new(NoHistory),
        entries: std::sync::Arc::new(NoHistory),
        undo: std::sync::Arc::new(NoHistory),
        erase: std::sync::Arc::new(NoHistory),
        free: comp.free_parts().clone(),
    };
    let err = comp.project_handlers(&parts).unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));
}

/// The coverage function on hand-made sets: an entry outside the manifest, a duplicate and an
/// unsorted list are named.
#[test]
fn coverage_names_each_bad_entry() {
    let majors: BTreeSet<String> = ["a.b@1", "a.c@1"].iter().map(|s| (*s).to_string()).collect();
    let handled: BTreeSet<String> = ["a.b@1"].iter().map(|s| (*s).to_string()).collect();
    let e = |id: &str| (id.to_string(), "no handler in x".to_string());
    assert!(coverage(&majors, &handled, &[e("a.c@1")]).is_empty());
    assert_eq!(
        coverage(&majors, &handled, &[e("a.c@1"), e("z.z@1")]),
        vec!["z.z@1: UNWIRED entry is not a major of the manifest in force".to_string()]
    );
    assert_eq!(
        coverage(&majors, &handled, &[e("a.c@1"), e("a.c@1")]),
        vec!["a.c@1: UNWIRED is not sorted or lists it twice".to_string()]
    );
    assert_eq!(coverage(&majors, &handled, &[]), vec!["a.c@1: no handler and no UNWIRED entry".to_string()]);
}
