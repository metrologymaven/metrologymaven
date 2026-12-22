//! D-093 on real projects: a command that is cancelled at any moment leaves the journal and the export
//! root as they were. (What a cancelled replay finds is tested in `src/compose/replay.rs`: the caller
//! gets no report of it.)
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{host, new_project, obj, plain_host, temp_dir, text_at};
use fid_bus::policy::fs::Roots;
use fid_bus_api::{ApiReply, BusCall, BusPort, CancelFlag, PortKind};
use fid_canon::CValue;
use fid_compose::{HostPort, ProjectRef};
use fid_store::{OpenMode, Store};
use fid_types::CommandId;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Is set once it has been read a number of times, and counts the readings after that.
struct After {
    reads: AtomicU64,
    limit: u64,
}

impl CancelFlag for After {
    fn is_cancelled(&self) -> bool {
        self.reads.fetch_add(1, Ordering::SeqCst) >= self.limit
    }
}

fn s(text: &str) -> CValue {
    CValue::Str(text.into())
}

fn port(base: &Path) -> HostPort {
    let root = |id: &str, kind: &str, dir: &str| {
        let path = base.join(dir);
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(path.to_str().unwrap()))])
    };
    let roots =
        CValue::Arr(vec![root("src", "import", "in"), root("work", "export", "out"), root("home", "export", "home")]);
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap());
    h.open_project(ProjectRef::Handle("root:home/p".to_string()), OpenMode::Write).unwrap();
    h.into_port()
}

fn call(command: &str, params: &[(&str, CValue)]) -> BusCall {
    BusCall { command: CommandId::parse(command).unwrap(), params: obj(params), dry_run: false }
}

/// The number of entries, and the files in the export root.
fn outside(base: &Path) -> (i64, Vec<String>) {
    let store = Store::open(&base.join("home/p"), OpenMode::Read).unwrap();
    let entries = store.read(|c| c.query_row("SELECT count(*) FROM entries", [], |r| r.get(0))).unwrap();
    let mut files: Vec<String> =
        fs::read_dir(base.join("out")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    files.sort();
    (entries, files)
}

/// Cancels `call` at its first look at the flag, its second, its fourth and so on, until it commits.
fn at_every_moment(base: &Path, port: &mut HostPort, call: &BusCall, files: usize) -> CValue {
    let before = outside(base);
    let mut limit = 0;
    loop {
        let flag = Arc::new(After { reads: AtomicU64::new(0), limit });
        match port.call_cancellable(call, flag) {
            ApiReply::Failed(e) => {
                assert_eq!((e.code(), e.reason()), ("cancelled", "requested"), "{call:?} at {limit}: {e:?}");
                assert_eq!(outside(base), before, "{call:?} at {limit}");
            }
            ApiReply::Committed { result, .. } => {
                // While it waits, before the handler and before the commit at least.
                assert!(limit >= 4, "{call:?} looks at the flag less than {limit} times");
                let after = outside(base);
                assert!(after.0 > before.0);
                assert_eq!(after.1.len(), before.1.len() + files);
                return result.unwrap();
            }
            other => panic!("{call:?} at {limit}: {other:?}"),
        }
        limit = (limit * 2).max(limit + 1);
        assert!(limit < 1 << 40, "{call:?} never ends");
    }
}

#[test]
fn a_command_that_is_cancelled_at_any_moment_leaves_nothing() {
    let base = temp_dir("cancel");
    for dir in ["in", "out", "home"] {
        fs::create_dir(base.join(dir)).unwrap();
    }
    new_project(&base.join("home"));
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/json/cmd/ok.json");
    fs::copy(data, base.join("in/data.json")).unwrap();
    let mut p = port(&base);
    let mut run =
        |command: &str, params: &[(&str, CValue)], files| at_every_moment(&base, &mut p, &call(command, params), files);
    run("import.qif_json@1", &[("source", s("root:src/data.json"))], 0);
    let points = (0..144).map(|i| (f64::from(i % 12) * 0.001, f64::from(i / 12) * 0.001));
    let points = points.map(|(x, y)| CValue::Arr([x, y, 0.0].map(CValue::Num).to_vec())).collect();
    let made = run("geo.create_point_set@1", &[("name", s("one")), ("points", CValue::Arr(points))], 0);
    let cloud = s(&text_at(&made, &["element"]).unwrap());
    let grid = [("cloud", cloud.clone()), ("spacing", CValue::Num(0.002))];
    run("cloud.subsample_grid@1", &grid, 0);
    let plane = run("fit.ls_plane@1", &[("element", cloud), ("name", s("plane"))], 0);
    run("journal.undo@1", &[], 0);
    run("journal.redo@1", &[], 0);
    let step = [
        ("elements", CValue::Arr(vec![s(&text_at(&plane, &["element"]).unwrap())])),
        ("target", s("root:work/plane.step")),
        ("unit", s("mm")),
        ("frame", s("world")),
    ];
    run("export.cad_step@1", &step, 1);

    // The same for a replay, which only reads.
    let before = outside(&base);
    let mut limit = 0;
    loop {
        let flag = Arc::new(After { reads: AtomicU64::new(0), limit });
        match p.call_cancellable(&call("journal.replay_exact@1", &[]), flag) {
            ApiReply::Failed(e) => assert_eq!(e.code(), "cancelled", "at {limit}: {e:?}"),
            ApiReply::Computed { result: Some(report) } => {
                assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "IDENTICAL", "at {limit}: {report:?}");
                break;
            }
            other => panic!("at {limit}: {other:?}"),
        }
        limit = (limit * 2).max(limit + 1);
    }
    assert!(limit > 16, "{limit}");
    assert_eq!(outside(&base), before);
    drop(p);
    fs::remove_dir_all(&base).unwrap();
}
