//! Exercise placement commands with the same parameter and result validators
//! as the composed bus, independently of the local designer CLI parser.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_registry::SideEffect;
use fid_report::layout::edit::{self, ALIGN, GROUP, ORDER, SET_BREAK};

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no authored quantities")))
    }

    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

#[test]
fn placement_request_and_result_contracts() {
    let defs = edit::command_defs().unwrap();
    assert_eq!(defs.len(), 4);
    let report = "01932ce1-0a01-7000-8000-00000000000a";
    let a = "01932ce1-0a01-7000-8000-00000000000b";
    let b = "01932ce1-0a01-7000-8000-00000000000c";
    let group = "01932ce1-0a01-7000-8000-00000000000d";
    for def in defs {
        let name = format!("{}@{}", def.id, def.major);
        assert_eq!(def.side_effect, SideEffect::W2);
        assert_eq!(def.effects, [name.as_str()]);
        let input = Compiled::compile(&def.params_schema).unwrap();
        let accepts = |fields: &str| {
            let json = format!(r#"{{"report":"{report}",{fields}}}"#);
            input.evaluate(&parse(json.as_bytes()).unwrap(), &NoHooks).is_ok()
        };
        let output = Compiled::compile(&def.result_schema).unwrap();
        let returns = |json: &str| output.evaluate_result(&parse(json.as_bytes()).unwrap(), &NoHooks).is_ok();
        assert!(!returns(r#"{"unexpected":true}"#));
        match name.as_str() {
            ALIGN => {
                assert!(accepts(&format!(r#""blocks":["{a}","{b}"],"mode":"centre-horizontal""#)));
                assert!(!accepts(&format!(r#""blocks":["{a}","{a}"],"mode":"left""#)));
                let frame = r#"{"x":"-1","y":"50","w":"100","h":"300"}"#;
                assert!(returns(&format!(r#"{{"frames":{{"{a}":{frame}}}}}"#)));
                assert!(!returns(&format!(r#"{{"frames":{{"bad-id":{frame}}}}}"#)));
            }
            GROUP => {
                assert!(accepts(&format!(r#""action":"group","blocks":["{a}","{b}"]"#)));
                assert!(accepts(&format!(r#""action":"ungroup","group":"{group}""#)));
                assert!(!accepts(&format!(r#""action":"group","group":"{group}","blocks":["{a}","{b}"]"#)));
                assert!(returns(&format!(r#"{{"group":"{group}"}}"#)));
                assert!(returns(r#"{"group":null}"#));
            }
            ORDER => {
                assert!(accepts(&format!(r#""block":"{a}","op":"back""#)));
                assert!(!accepts(&format!(r#""block":"{a}","op":"left""#)));
                assert!(returns(&format!(r#"{{"z_order":["{b}","{a}"]}}"#)));
            }
            SET_BREAK => {
                assert!(accepts(&format!(r#""block":"{a}","mode":"keep_together""#)));
                assert!(!accepts(&format!(r#""block":"{a}","mode":"keep_together","repeat_header_rows":"-1""#)));
                assert!(returns(r#"{"mode":"continue_on_next_page","repeat_header_rows":"2"}"#));
            }
            _ => panic!("unexpected edit"),
        }
    }
}
