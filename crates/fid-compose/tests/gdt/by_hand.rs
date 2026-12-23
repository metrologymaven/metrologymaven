//! What a command of another crate reads to store a value that no check of the program made, such as a reading
//! typed in by hand.

use super::*;
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_canon::parse;
use fid_compose::{tolerances, unwired_list, HandlerSource, HANDLER_SOURCES};
use fid_registry::CommandDef;

/// Answers with the standard of the characteristic `char`, whose defaults are those of the rules.
struct Asks;

impl Handler for Asks {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let char = id(params.value(), "char");
        let found = tolerances(view, &char)?;
        let specs = &found.gdt.specs;
        let spec = specs.require_governing_spec(fid_io_reg::Principal::Human, &char, &found.gdt.dprof).unwrap();
        assert_eq!(*spec.defaults_profile(), found.rules.profile().reference());
        let standards = spec.standards().iter().map(|x| s(&x.to_string())).collect();
        Ok((Vec::new(), Some(obj(&[("standards", CValue::Arr(standards))]))))
    }
}

fn asks_def() -> CommandDef {
    let json = r#"{"id":"demo.ask","major":1,"title":"Demo","description":"A test-only command.",
"params_schema":{"type":"object","additionalProperties":false,"required":["char"],"properties":{"char":{"type":"string"}}},
"result_schema":{"type":"object"},"side_effect":"R0","mcp_projection":"exposed","determinism":"D0",
"idempotency":"natural","fs_effect":"none","undo":"not_undoable","preconditions":[],"effects":[],
"algorithms":[],"exposure":["cli","gui","mcp"],"human_only":false,"network":"none","cli_bare":false,
"lifecycle":{"state":"active","since":"2026-12-23"},"web":"available"}"#;
    CommandDef::from_value(parse(json.as_bytes()).unwrap()).unwrap()
}

/// The answer is there after the one command that the refusal names, and a session that opens the project later
/// reads the same.
#[test]
fn a_value_made_elsewhere_finds_its_standard_and_the_rules() {
    let base = temp_dir("gdt-by-hand");
    new_project(&base);
    let session = || {
        let mut defs = fid_compose::workspace_defs().unwrap();
        defs.push(asks_def());
        let demo =
            HandlerSource { krate: "demo", project: |set, _| set.register(asks_def(), Box::new(Asks)), free: None };
        let sources = HANDLER_SOURCES.into_iter().chain([demo]).collect();
        let catalogue = fid_registry_build::workspace_catalogue().unwrap();
        let comp = Composition::new(defs, catalogue, sources, unwired_list()).unwrap();
        let mut h =
            InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), comp).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let mut t = session();
    let plan = part(&mut t).plan;
    refused(&mut t, "demo.ask@1", &[("char", s("anything"))], "accept_rules");
    ok(&mut t, "gdt.set_plan_spec@1", &[("plan", s(&plan)), ("accept_rules", CValue::Bool(true))]);
    let char = characteristic(&mut t, &plan, "flat", FLATNESS);
    let of_char = [("char", s(&char))];
    let answer = ok(&mut t, "demo.ask@1", &of_char);
    assert_eq!(member(&answer, &["standards"]), CValue::Arr(vec![s("std:asme:y14.5:2018")]));
    refused(&mut t, "demo.ask@1", &[("char", s("nobody"))], "nobody");
    drop(t);
    assert_eq!(ok(&mut session(), "demo.ask@1", &of_char), answer);
}
