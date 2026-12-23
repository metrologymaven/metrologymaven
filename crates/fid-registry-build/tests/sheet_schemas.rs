//! Validate the actual report table export requests and canonical responses at the bus boundary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_registry::{tool_name, SideEffect};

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
fn table_exports_are_bounded_root_writes_with_closed_receipts() {
    let defs = fid_report_out::sheet::command_defs().unwrap();
    assert_eq!(defs.len(), 2);
    let digest = format!("sha256:{}", "a".repeat(64));
    let report = "01932ce1-0a01-7000-8000-00000000000a";
    for (def, name, field, target) in
        [(&defs[0], "export_csv", "base", "bracket"), (&defs[1], "export_spreadsheet", "name", "bracket.xlsx")]
    {
        assert_eq!(def.id, format!("report.{name}"));
        assert_eq!(def.major, 1);
        assert_eq!(def.side_effect, SideEffect::W1);
        assert_eq!(def.fs_effect.as_str(), "write_root");
        // The picture of a comparison is the same on one kind of computer only.
        assert_eq!(def.determinism.as_str(), "D1");
        assert_eq!(tool_name(&def.id, def.major), format!("report_{name}"));
        assert_eq!(def.effects, [format!("report.{name}@1")]);
        let params = Compiled::compile(&def.params_schema).unwrap();
        let request = |id: &str, root: &str, file: &str, extra: &str| {
            let raw = format!(r#"{{"resolved":"{id}","root":"{root}","{field}":"{file}"{extra}}}"#);
            params.evaluate(&parse(raw.as_bytes()).unwrap(), &NoHooks).is_ok()
        };
        for id in [&digest[..], report] {
            assert!(request(id, "root://out", target, ""));
            assert!(request(id, "root://out", target, r#","preview":true"#));
        }
        assert!(!request(report, "root://out", target, r#","preview":"yes""#));
        assert!(!request(report, "root://out", target, r#","dry_run":true"#));
        for root in ["/tmp", "root://out/subdir", "root://../outside", "root://"] {
            assert!(!request(report, root, target, ""));
        }
        // The export itself refuses a name, since a pattern would not say what is wrong with it.
        assert!(request(report, "root://out", "Pr\u{fc}f block.xlsx", ""));
        assert!(!request(report, "root://out", target, r#","principal":"someone""#));
        assert!(!request(report, "root://out", target, r#","units":"other""#));
        assert_eq!(request(report, "root://out", target, r#","units":"si""#), name == "export_spreadsheet");
        let result = Compiled::compile(&def.result_schema).unwrap();
        let file = if field == "name" { target } else { "bracket-01.csv" };
        let single = format!(
            r#"{{"report":"{digest}","dry_run":true,"files":[{{"root":"root://out","name":"{file}","bytes":"12","sha256":"{digest}"}}],"left_out":["1 mesh is not in this report: Scan."]}}"#
        );
        let accepts = |s: &str| result.evaluate_result(&parse(s.as_bytes()).unwrap(), &NoHooks).is_ok();
        assert_eq!(accepts(&single), field == "name");
        let meta = format!(r#",{{"root":"root://out","name":"bracket-meta.json","bytes":"42","sha256":"{digest}"}}]"#);
        let old = r#""leftovers":["bracket-03.csv"]}"#;
        let several = single.replacen(']', &meta, 1).replace("]}", &format!("],{old}"));
        // Only an export of several files can leave one of an earlier export.
        assert!(!accepts(&single.replace("Scan.\"]}", &format!("Scan.\"],{old}"))));
        assert!(!accepts(&several.replace(&format!(",{old}"), "}")));
        let response = if field == "name" { single } else { several };
        assert!(accepts(&response));
        assert!(!accepts(&response.replace(r#""12""#, "12")));
        assert!(!accepts(&response.replace("root://out", "/tmp")));
        // Who exports is always told whether something is missing (D-102).
        assert!(!accepts(&response.replace(r#","left_out":["1 mesh is not in this report: Scan."]"#, "")));
    }
}
