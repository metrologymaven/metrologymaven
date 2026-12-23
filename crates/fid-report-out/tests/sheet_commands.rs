//! The CLI and MCP adapters use actual report storage, golden exports and
//! the filesystem sink. The test journal observes the boundary before placement.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_report::bind::{
    GenError, MemoryResolvedStore, MemoryScratch, ResolvedReport, ResolvedStore, SaveReportEvent, ScratchStore,
};
use fid_report::doc::ReportId;
use fid_report_out::sheet::command::{
    execute, invoke_cli, invoke_mcp, CommandError, ExportJournal, ReportResolver, SheetEnv, MAX_PARAMS_BYTES, MCP_CSV,
    MCP_SPREADSHEET,
};
use fid_report_out::sheet::SheetExportError;
use fid_report_out::ExportSink;
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const REPORT: &str = "019a9f00-0003-7000-8000-000000000abc";
const ROOT: &str = "root://exports";
const CSV: &str = r#"{"resolved":"$id","root":"root://exports","base":"bracket"}"#;
const BOOK: &str = r#"{"resolved":"$id","root":"root://exports","name":"bracket.xlsx"}"#;
const GOLDEN: [(&str, &[u8]); 4] = [
    ("bracket-01.csv", include_bytes!("../../../fixtures/rpt/output/sheet/bracket-01.csv")),
    ("bracket-02.csv", include_bytes!("../../../fixtures/rpt/output/sheet/bracket-02.csv")),
    ("bracket-meta.json", include_bytes!("../../../fixtures/rpt/output/sheet/bracket-meta.json")),
    ("bracket.xlsx", include_bytes!("../../../fixtures/rpt/output/sheet/bracket.xlsx")),
];

fn bracket() -> ResolvedReport {
    let bytes = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
    ResolvedReport::from_canonical_bytes(bytes).unwrap()
}

fn saved(report: &ResolvedReport) -> MemoryResolvedStore {
    let mut store = MemoryResolvedStore::new();
    let event = SaveReportEvent {
        project: "019a9f00-0003-7000-8000-000000000def".parse().unwrap(),
        report: ReportId::new(REPORT.parse().unwrap()).unwrap(),
        resolved_digest: report.digest,
        head: report.provenance.head,
    };
    store.commit_saved(report.to_content_canonical_bytes().unwrap(), event).unwrap();
    store
}

struct Root {
    dir: PathBuf,
    roots: RootSet,
    local: BTreeSet<RootId>,
}

impl Root {
    fn new() -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("fid-sheet-command-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut roots = RootSet::new();
        let id = RootId::new("exports").unwrap();
        roots.insert(id.clone(), RootAccess::Export, &dir);
        Self { dir, roots, local: [id].into() }
    }

    fn env<'a>(&'a self, reports: &'a dyn ReportResolver, journal: &'a mut Journal) -> SheetEnv<'a> {
        SheetEnv { reports, journal, principal: Principal::Agent, sink: ExportSink::new(&self.roots, &self.local) }
    }

    fn count(&self) -> usize {
        fs::read_dir(&self.dir).unwrap().count()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[derive(Default)]
struct Journal {
    events: Vec<CValue>,
    failures: Vec<SheetExportError>,
    refuse: bool,
    refuse_failure: bool,
    late: Option<PathBuf>,
    staged: Option<(PathBuf, usize)>,
}

impl ExportJournal for Journal {
    fn append(&mut self, event: &CValue) -> Result<(), &'static str> {
        if let Some((dir, n)) = self.staged.take() {
            let entries: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            assert_eq!(entries.len(), n);
            assert!(entries.iter().all(|name| name.to_str().unwrap().starts_with(".fid-tmp-")));
        }
        if self.refuse {
            return Err("refused");
        }
        self.events.push(parse(&to_canonical_bytes(event).unwrap()).unwrap());
        if let Some(path) = self.late.take() {
            fs::write(path, b"other writer").unwrap();
        }
        Ok(())
    }

    fn placement_failed(&mut self, event: &CValue, failure: &SheetExportError) -> Result<(), &'static str> {
        assert_eq!(Some(&parse(&to_canonical_bytes(event).unwrap()).unwrap()), self.events.last());
        self.failures.push(failure.clone());
        if self.refuse_failure {
            return Err("failure event refused");
        }
        Ok(())
    }
}

fn field<'a>(object: &'a CValue, name: &str) -> &'a CValue {
    let CValue::Obj(fields) = object else { panic!("object expected") };
    &fields[name]
}

/// The files of a result as the journal has them.
fn recorded(files: &CValue, replaced: bool) -> CValue {
    let CValue::Arr(files) = files else { panic!() };
    let of = |file: &CValue| {
        let CValue::Obj(mut file) = file.clone() else { panic!() };
        if replaced {
            let old = ["bytes", "sha256"].map(|k| (k.to_owned(), file[k].clone()));
            file.insert("replaced".to_owned(), CValue::Obj(old.into()));
        }
        CValue::Obj(file)
    };
    CValue::Arr(files.iter().map(of).collect())
}

#[test]
fn csv_by_saved_id_then_digest_has_the_same_golden_files_and_receipts() {
    let report = bracket();
    let store = saved(&report);
    let root = Root::new();
    let mut log = Journal { staged: Some((root.dir.clone(), 3)), ..Journal::default() };
    let mut args = vec![
        "fid",
        "report",
        "export-csv",
        "--resolved",
        REPORT,
        "--root",
        ROOT,
        "--base",
        "bracket",
        "--json",
        "--dry-run",
    ];
    let dry = parse(&invoke_cli(&args, &mut root.env(&store, &mut log)).unwrap()).unwrap();
    assert_eq!(field(&dry, "dry_run"), &CValue::Bool(true));
    for (verb, flag) in [("export-csv", "--base=--draft"), ("export-spreadsheet", "--name=--draft.xlsx")] {
        let argv = &["fid", "report", verb, "--resolved", REPORT, "--root", ROOT, flag, "--dry-run"];
        let output = invoke_cli(argv, &mut root.env(&store, &mut log)).unwrap();
        assert!(String::from_utf8(output).unwrap().contains("--draft"));
    }
    assert_eq!(root.count(), 0);
    assert!(log.events.is_empty());
    args.pop();
    let actual = invoke_cli(&args, &mut root.env(&store, &mut log)).unwrap();
    let result = parse(&actual).unwrap();
    assert_eq!(field(&result, "dry_run"), &CValue::Bool(false));
    assert_eq!(field(&result, "files"), field(&dry, "files"));
    assert_eq!(field(&result, "report"), &CValue::Str(report.digest.as_str().into()));
    let second = CSV.replace("$id", report.digest.as_str()).replace('}', r#","overwrite":true}"#);
    assert_eq!(invoke_mcp(MCP_CSV, second.as_bytes(), &mut root.env(&store, &mut log)).unwrap(), actual);
    assert_eq!(log.events.len(), 2);
    for (n, event) in log.events.iter().enumerate() {
        assert_eq!(field(event, "type"), &CValue::Str("report.export_csv@1".into()));
        // The second one replaces the files of the first with the same bytes.
        assert_eq!(field(event, "files"), &recorded(field(&result, "files"), n == 1));
        assert_eq!(field(event, "report"), field(&result, "report"));
    }
    assert_eq!(root.count(), 3);
    for (name, bytes) in &GOLDEN[..3] {
        assert!(fs::read(root.dir.join(name)).unwrap() == *bytes, "{name}");
    }
}

#[test]
fn cli_and_mcp_preview_spellings_agree_without_writes() {
    let store = saved(&bracket());
    let root = Root::new();
    let mut log = Journal::default();
    for (tool, template, verb, flag, file) in [
        (MCP_CSV, CSV, "export-csv", "--base", "bracket"),
        (MCP_SPREADSHEET, BOOK, "export-spreadsheet", "--name", "bracket.xlsx"),
    ] {
        let params = template.replace("$id", REPORT).replace('}', r#","preview":true}"#);
        let mut env = root.env(&store, &mut log);
        let expected = invoke_mcp(tool, params.as_bytes(), &mut env).unwrap();
        assert_eq!(field(&parse(&expected).unwrap(), "dry_run"), &CValue::Bool(true));
        let legacy = params.replace("preview", "dry_run");
        assert_eq!(invoke_mcp(tool, legacy.as_bytes(), &mut env).unwrap(), expected);
        let mut args = vec!["fid", "report", verb, "--resolved", REPORT, "--root", ROOT, flag, file];
        for alias in ["--dry-run", "--preview"] {
            args.push(alias);
            assert_eq!(invoke_cli(&args, &mut env).unwrap(), expected);
            args.pop();
        }
        args.extend(["--dry-run", "--preview"]);
        assert!(invoke_cli(&args, &mut env).is_err());
    }
    assert_eq!(root.count(), 0);
    assert!(log.events.is_empty() && log.failures.is_empty());
}

#[test]
fn spreadsheet_from_scratch_checks_units_and_overwrites_deterministically() {
    let report = bracket();
    let mut scratch = MemoryScratch::new();
    scratch.put(&report).unwrap();
    let root = Root::new();
    let mut log = Journal { staged: Some((root.dir.clone(), 1)), ..Journal::default() };
    let params = BOOK.replace("$id", report.digest.as_str());
    let si = params.replace('}', r#","units":"si"}"#);
    let e = invoke_mcp(MCP_SPREADSHEET, si.as_bytes(), &mut root.env(&scratch, &mut log)).unwrap_err();
    assert_eq!(e.code(), "report.units_mismatch");
    let dry = params.replace('}', r#","preview":true}"#);
    let checked = invoke_mcp(MCP_SPREADSHEET, dry.as_bytes(), &mut root.env(&scratch, &mut log)).unwrap();
    let typed = execute("report.export_spreadsheet@1", dry.as_bytes(), &mut root.env(&scratch, &mut log)).unwrap();
    assert_eq!(typed.to_value(), parse(&checked).unwrap());
    assert!(log.events.is_empty());
    assert_eq!(root.count(), 0);
    let first = invoke_mcp(MCP_SPREADSHEET, params.as_bytes(), &mut root.env(&scratch, &mut log)).unwrap();
    assert!(fs::read(root.dir.join(GOLDEN[3].0)).unwrap() == GOLDEN[3].1);
    let args = [
        "fid",
        "report",
        "export-spreadsheet",
        "--resolved",
        report.digest.as_str(),
        "--root",
        ROOT,
        "--name",
        "bracket.xlsx",
        "--units",
        "authored",
        "--overwrite",
        "--json",
    ];
    assert_eq!(invoke_cli(&args, &mut root.env(&scratch, &mut log)).unwrap(), first);
    assert!(fs::read(root.dir.join(GOLDEN[3].0)).unwrap() == GOLDEN[3].1);
    assert_eq!(root.count(), 1);
    assert_eq!(log.events.len(), 2);
    let result = parse(&first).unwrap();
    assert_eq!(field(&result, "files"), field(&parse(&checked).unwrap(), "files"));
    for (n, event) in log.events.iter().enumerate() {
        assert_eq!(field(event, "type"), &CValue::Str("report.export_spreadsheet@1".into()));
        // The second one replaces the files of the first with the same bytes.
        assert_eq!(field(event, "files"), &recorded(field(&result, "files"), n == 1));
    }
}

#[test]
fn prepare_or_journal_refusal_leaves_no_temporary_files_or_events() {
    let store = saved(&bracket());
    let root = Root::new();
    let mut log = Journal::default();
    let path = root.dir.join("bracket-02.csv");
    fs::write(&path, b"existing").unwrap();
    let params = CSV.replace("$id", REPORT);
    let e = invoke_mcp(MCP_CSV, params.as_bytes(), &mut root.env(&store, &mut log)).unwrap_err();
    assert_eq!(e.code(), "report.export_exists");
    assert_eq!(root.count(), 1);
    log.refuse = true;
    let overwrite = params.replace('}', r#","overwrite":true}"#);
    for (tool, p) in [(MCP_CSV, overwrite), (MCP_SPREADSHEET, BOOK.replace("$id", REPORT))] {
        let e = invoke_mcp(tool, p.as_bytes(), &mut root.env(&store, &mut log)).unwrap_err();
        assert_eq!(e.code(), "report.export_journal");
        assert_eq!(root.count(), 1);
        assert_eq!(fs::read(&path).unwrap(), b"existing");
    }
    assert!(log.events.is_empty() && log.failures.is_empty());
}

#[test]
fn overwrite_preview_preserves_old_files_until_the_write() {
    let store = saved(&bracket());
    let root = Root::new();
    let mut log = Journal::default();
    for (name, _) in GOLDEN {
        fs::write(root.dir.join(name), b"previous").unwrap();
    }
    for (tool, template) in [(MCP_CSV, CSV), (MCP_SPREADSHEET, BOOK)] {
        let req = template.replace("$id", REPORT).replace('}', r#","overwrite":true}"#);
        let preview = req.replace('}', r#","preview":true}"#);
        invoke_mcp(tool, preview.as_bytes(), &mut root.env(&store, &mut log)).unwrap();
    }
    assert!(log.events.is_empty());
    for (name, _) in GOLDEN {
        assert_eq!(fs::read(root.dir.join(name)).unwrap(), b"previous");
    }
    for (tool, template) in [(MCP_CSV, CSV), (MCP_SPREADSHEET, BOOK)] {
        let req = template.replace("$id", REPORT).replace('}', r#","overwrite":true}"#);
        invoke_mcp(tool, req.as_bytes(), &mut root.env(&store, &mut log)).unwrap();
    }
    assert_eq!(log.events.len(), 2);
    for (name, expected) in GOLDEN {
        assert!(fs::read(root.dir.join(name)).unwrap() == expected, "{name}");
    }
}

#[test]
fn secondary_journal_error_preserves_already_placed_file_names() {
    let store = saved(&bracket());
    let root = Root::new();
    let late = root.dir.join("bracket-02.csv");
    let mut log = Journal { late: Some(late.clone()), refuse_failure: true, ..Journal::default() };
    let params = CSV.replace("$id", REPORT);
    let failure = invoke_mcp(MCP_CSV, params.as_bytes(), &mut root.env(&store, &mut log)).unwrap_err();
    assert_eq!(failure.code(), "report.export_partial");
    assert!(failure.to_string().contains(GOLDEN[0].0));
    let CommandError::Journal { reason, placement: Some(SheetExportError::Partial { placed, .. }) } = failure else {
        panic!("expected both causes")
    };
    assert_eq!(reason, "failure event refused");
    assert_eq!(placed[0].as_str(), GOLDEN[0].0);
    assert_eq!(fs::read(late).unwrap(), b"other writer");
    assert_eq!(log.events.len(), 1);
}

#[test]
fn late_collision_records_failure_and_preserves_another_writers_file() {
    let store = saved(&bracket());
    for (tool, template, late) in [(MCP_CSV, CSV, "bracket-02.csv"), (MCP_SPREADSHEET, BOOK, "bracket.xlsx")] {
        let root = Root::new();
        let path = root.dir.join(late);
        let mut log = Journal { late: Some(path.clone()), ..Journal::default() };
        let params = template.replace("$id", REPORT);
        let e = invoke_mcp(tool, params.as_bytes(), &mut root.env(&store, &mut log)).unwrap_err();
        assert_eq!(log.events.len(), 1);
        let CommandError::Sheet(failure) = e else { panic!("expected placement error") };
        assert_eq!(log.failures.as_slice(), std::slice::from_ref(&failure));
        assert_eq!(fs::read(path).unwrap(), b"other writer");
        if tool == MCP_CSV {
            let SheetExportError::Partial { placed, .. } = failure else { panic!("partial export expected") };
            assert_eq!(placed.len(), 1);
            assert_eq!(placed[0].as_str(), GOLDEN[0].0);
            assert!(fs::read(root.dir.join(GOLDEN[0].0)).unwrap() == GOLDEN[0].1);
            assert_eq!(root.count(), 2);
        } else {
            assert_eq!(failure.code(), "report.export_exists");
            assert_eq!(root.count(), 1);
        }
    }
}

#[test]
fn malformed_requests_and_untrusted_paths_do_not_write() {
    let store = saved(&bracket());
    let root = Root::new();
    let mut log = Journal::default();
    let valid = CSV.replace("$id", REPORT);
    for request in [
        valid.replace('}', r#","principal":"human"}"#),
        valid.replace('}', r#","dry_run":"true"}"#),
        valid.replace('}', r#","preview":"true"}"#),
        valid.replace('}', r#","preview":false,"dry_run":true}"#),
        valid.replace('}', r#","base":"other"}"#),
        valid.replace('}', r#","name":"other.xlsx"}"#),
        valid.replace(ROOT, "../exports"),
        valid.replace(ROOT, "root://exports/path"),
        valid.replace(ROOT, "root://unknown"),
        valid.replace("bracket", "../bracket"),
        valid.replace(REPORT, "bad-id"),
        valid.replace(REPORT, "019a9f00-0003-7000-8000-000000000123"),
        format!("{valid}{}", " ".repeat(MAX_PARAMS_BYTES)),
    ] {
        assert!(invoke_mcp(MCP_CSV, request.as_bytes(), &mut root.env(&store, &mut log)).is_err());
    }
    let malformed = BOOK.replace("$id", REPORT).replace(".xlsx", ".xls");
    let e = invoke_mcp(MCP_SPREADSHEET, malformed.as_bytes(), &mut root.env(&store, &mut log)).unwrap_err();
    assert_eq!(e.code(), "report.export_name_invalid");
    let mut args = vec!["fid", "report", "export-csv", "--resolved", REPORT, "--root", ROOT, "--base", "bracket"];
    args.extend(["--base", "new"]);
    assert!(invoke_cli(&args, &mut root.env(&store, &mut log)).is_err());
    assert!(log.events.is_empty() && log.failures.is_empty());
    assert_eq!(root.count(), 0);
}

#[test]
fn stale_or_incorrect_resolver_output_is_rejected_before_preparation() {
    struct Stale(ResolvedReport);
    impl ReportResolver for Stale {
        fn latest_saved(&self, _: &ReportId) -> Result<Option<Digest>, GenError> {
            Ok(Some(self.0.digest))
        }
        fn by_digest(&self, _: &Digest) -> Result<Option<ResolvedReport>, GenError> {
            let mut report = self.0.clone();
            report.provenance.kernel_version.push_str("-stale");
            Ok(Some(report))
        }
    }
    let root = Root::new();
    let mut log = Journal::default();
    let stale = Stale(bracket());
    for id in [REPORT, Digest::TOMBSTONE.as_str()] {
        let params = CSV.replace("$id", id);
        let e = invoke_mcp(MCP_CSV, params.as_bytes(), &mut root.env(&stale, &mut log)).unwrap_err();
        assert_eq!(e.code(), "report.store_invalid");
    }
    assert!(log.events.is_empty() && log.failures.is_empty());
    assert_eq!(root.count(), 0);
}
