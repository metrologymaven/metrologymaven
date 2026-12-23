//! Several pieces in one run, a stage each. Every piece keeps its own results and its own decisions.

use super::one_state::{array, case, deciding, flag, Case};
use super::*;

const RECORD: &str = "check.record_decision@1";

/// Measures the top of the next piece, which is `high` mm out of flat, and gives its stage and the answer of the
/// check.
fn piece(t: &mut Track, c: &Case, label: &str, high: f64) -> (String, CValue) {
    let stage = id(&ok(t, "project.add_stage@1", &[("run", s(&c.run)), ("label", s(label))]), "stage");
    ok(t, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let result = top(t, c, high);
    (stage, result)
}

/// Checks a new measurement of the top of the piece in the active stage.
fn top(t: &mut Track, c: &Case, high: f64) -> CValue {
    let points = given(t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, high / 2.0 * (u - 1.0) * (v - 1.0)]));
    let of = [("char", s(&c.char)), ("run", s(&c.run)), ("points", s(&points))];
    let [char, run, points] = of;
    let size = sizes(&[("points", &[100.0, 60.0])]);
    ok(t, "check.eval_flatness@1", &[char, run, points, size, one_setup()])
}

/// The words `status value decision piece` of each result, and how many decisions it shows.
fn rows(t: &mut Track) -> Vec<(String, usize)> {
    let all = array(&ok(t, "gdt.list_results@1", &[]), "results");
    let one = |r: &CValue| ["status", "value", "decision", "stage_label"].map(|k| id(r, k)).join(" ");
    all.iter().map(|r| (one(r), array(r, "decisions").len())).collect()
}

fn of_stage(c: &Case, stage: &str) -> Vec<(&'static str, CValue)> {
    let mut params = deciding(&c.char, &c.run);
    params.push(("stage", s(stage)));
    params
}

/// The tolerance is 0.012 mm. The first piece is bad and stays bad whatever is measured on the second.
#[test]
fn a_bad_piece_stays_when_the_next_is_checked() {
    let c = case("gdt-pieces");
    let mut t = open(&c.base, true);
    let (one, result) = piece(&mut t, &c, "Piece 1", 0.1);
    assert_eq!((id(&result, "stage"), id(&result, "stage_label")), (one.clone(), "Piece 1".to_owned()));
    let kept = ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    assert_eq!((id(&kept, "outcome"), id(&kept, "stage_label")), ("NONCONFORMS".to_owned(), "Piece 1".to_owned()));

    let (two, result) = piece(&mut t, &c, "Piece 2", 0.002);
    assert_eq!(member(&result, &["supersedes"]), CValue::Null);
    // Without a stage the active one is meant.
    let kept = ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    assert_eq!((id(&kept, "outcome"), id(&kept, "stage")), ("CONFORMS".to_owned(), two.clone()));
    let both = [("active 0.1 NONCONFORMS Piece 1".to_owned(), 1), ("active 0.002 CONFORMS Piece 2".to_owned(), 1)];
    assert_eq!(rows(&mut t), both);
    let listed = array(&ok(&mut t, "gdt.list_results@1", &[]), "results");
    assert!(listed.iter().all(|r| !flag(r, "decided_before")), "{listed:?}");

    // Each stored record names its stage, and is found under it.
    for (stage, high) in [(&one, 1e-4), (&two, 2e-6)] {
        let of = [("char", s(&c.char)), ("run", s(&c.run)), ("stage", s(stage))];
        let record = ok(&mut t, "gdt.get_result@1", &of);
        assert_eq!((id(&record, "stage"), id(&record, "schema")), (stage.clone(), "fid.gdt-result/4".to_owned()));
        assert!((bits(&member(&record, &["value", "value"])) - high).abs() < 1e-12, "{record:?}");
        let again = ok(&mut t, "check.decide_result@1", &of_stage(&c, stage));
        assert_eq!(id(&again, "stage"), *stage);
        assert_eq!(id(&again, "outcome"), if *stage == one { "NONCONFORMS" } else { "CONFORMS" });
    }
    // A stage also goes by its label.
    assert_eq!(id(&ok(&mut t, "check.decide_result@1", &of_stage(&c, "Piece 1")), "stage"), one);
    assert_eq!(id(&ok(&mut t, "check.decide_result@1", &of_stage(&c, "active")), "stage"), two);
    let wrong = of_stage(&c, "01a2a1f9-f925-75fd-954b-fc5ed0d21cab");
    refused(&mut t, "check.decide_result@1", &wrong, "Piece 1");
    // A stage without a result is active: none of the two is taken by chance.
    let next = id(&ok(&mut t, "project.add_stage@1", &[("run", s(&c.run)), ("label", s("Piece 3"))]), "stage");
    ok(&mut t, "project.set_active_stage@1", &[("stage", s(&next))]);
    refused(&mut t, "check.decide_result@1", &deciding(&c.char, &c.run), "result_not_found");
    refused(&mut t, "gdt.get_result@1", &[("char", s(&c.char)), ("run", s(&c.run))], "Piece 2");

    // The second piece again: only its own result is replaced, also for a later session.
    ok(&mut t, "project.set_active_stage@1", &[("stage", s(&two))]);
    let result = top(&mut t, &c, 0.003);
    assert_ne!(member(&result, &["supersedes"]), CValue::Null);
    drop(t);
    let mut t = open(&c.base, false);
    let want = [
        ("active 0.1 NONCONFORMS Piece 1", 1),
        ("superseded 0.002 STALE Piece 2", 1),
        ("active 0.003 NOT_EVALUATED Piece 2", 1),
    ];
    assert_eq!(rows(&mut t), want.map(|(r, n)| (r.to_owned(), n)));
}

/// A datum is measured on every piece. The datum of the second piece leaves the verdict on the first as it is, and
/// needs no word that it replaces something; another direction does change the first.
#[test]
fn the_datum_of_the_next_piece_changes_nothing_for_the_first() {
    let c = case("gdt-pieces-datum");
    let mut t = open(&c.base, true);
    let body = located("Parallelism", "0.012", "planar", "A", None);
    let char = characteristic(&mut t, &c.plan, "parallelism", &body);
    let define = |face: &str, z: f64| {
        let along = CValue::Arr([0.0, 0.0, z].map(CValue::Num).to_vec());
        [("label", s("A")), ("feature", s(face)), ("feature_type", s("plane")), ("direction", along)]
    };
    let size: &[f64] = &[100.0, 60.0];
    let mut stages = Vec::new();
    // The top of the first piece leans by 0.1 mm over 100 mm, that of the second by 0.002 mm.
    for (label, lean, outcome) in [("Piece 1", 0.1, "NONCONFORMS"), ("Piece 2", 0.002, "CONFORMS")] {
        let stage = id(&ok(&mut t, "project.add_stage@1", &[("run", s(&c.run)), ("label", s(label))]), "stage");
        ok(&mut t, "project.set_active_stage@1", &[("stage", s(&stage))]);
        let low = given(&mut t, "low", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
        let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + lean / 2.0 * u]));
        ok(&mut t, "gdt.define_datum@1", &define(&low, -1.0));
        let of = [("char", s(&char)), ("run", s(&c.run)), ("points", s(&top))];
        let [a, b, d] = of;
        let result =
            ok(&mut t, "check.eval_parallelism@1", &[a, b, d, sizes(&[("points", size), ("A", size)]), one_setup()]);
        measured(&result, lean, "mm");
        assert_eq!(id(&ok(&mut t, RECORD, &deciding(&char, &c.run)), "outcome"), outcome);
        stages.push((stage, low));
    }
    let both = [("active 0.1 NONCONFORMS Piece 1".to_owned(), 1), ("active 0.002 CONFORMS Piece 2".to_owned(), 1)];
    assert_eq!(rows(&mut t), both);
    let mut first = deciding(&char, &c.run);
    first.push(("stage", s("Piece 1")));
    assert_eq!(id(&ok(&mut t, "check.decide_result@1", &first), "outcome"), "NONCONFORMS");
    // The same words for the second piece are a change that has to be asked for, and so is another direction.
    let [(_, low), (_, other)] = [&stages[0], &stages[1]];
    refused(&mut t, "gdt.define_datum@1", &define(other, -1.0), "datum_label_exists");
    refused(&mut t, "gdt.define_datum@1", &define(other, 1.0), "datum_label_exists");
    ok(&mut t, "project.set_active_stage@1", &[("stage", s(&stages[0].0))]);
    refused(&mut t, "gdt.define_datum@1", &define(low, 1.0), "datum_label_exists");
    let turned = [&define(low, 1.0)[..], &[("replace", CValue::Bool(true))]].concat();
    ok(&mut t, "gdt.define_datum@1", &turned);
    let old = [("active 0.1 STALE Piece 1".to_owned(), 1), ("active 0.002 STALE Piece 2".to_owned(), 1)];
    assert_eq!(rows(&mut t), old);
}

fn copied(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for f in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let to = to.join(f.file_name());
        if f.path().is_dir() {
            copied(&f.path(), &to);
        } else {
            std::fs::copy(f.path(), to).unwrap();
        }
    }
}

/// A copy of a project and a catalog that an older program made.
fn older(name: &str, fixture: &str) -> std::path::PathBuf {
    let base = temp_dir(name);
    let old = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(fixture);
    copied(&old.join("p"), &base.join("p"));
    for empty in ["kernels", "tmp"] {
        std::fs::create_dir_all(base.join("p").join(empty)).unwrap();
    }
    std::fs::copy(old.join("catalog.sqlite"), base.join("settings.sqlite")).unwrap();
    base
}

/// A session with the settings and the catalog in `base`.
fn with_catalog(base: &std::path::Path) -> Track {
    let host = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    tracker(host.with_catalog_settings(base.join("settings")).into_transport())
}

/// Asks a catalog command.
fn ask(base: &std::path::Path, command: &str, params: &[(&str, CValue)]) -> CValue {
    done(send(&mut with_catalog(base), command, obj(params)))
}

/// A catalog that cannot be used is refused in words, with its code, and stays as it is.
#[test]
fn a_catalog_that_cannot_be_used_is_told_in_words() {
    let base = temp_dir("gdt-catalog-bad");
    let bad = b"not a catalog, only a text that somebody put there";
    std::fs::write(base.join("settings.sqlite"), bad).unwrap();
    refused(&mut with_catalog(&base), "stats.query_results@1", &[], "stats.catalog_corrupt: database is corrupt");
    assert_eq!(std::fs::read(base.join("settings.sqlite")).unwrap(), bad);
}

/// A project and a catalog of a program that kept one result for the two pieces (`fixtures/gdt/old_project`). Both
/// show the bad first piece again, and nobody has to ask for that.
#[test]
fn a_project_of_an_older_program_shows_the_first_piece_again() {
    let base = older("gdt-pieces-old", "gdt/old_project");
    let mut t = open(&base, true);
    let both = [("active 0.1 NONCONFORMS Piece 1".to_owned(), 1), ("active 0.002 CONFORMS Piece 2".to_owned(), 1)];
    assert_eq!(rows(&mut t), both);
    drop(t);
    let seen = || {
        let all = array(&ask(&base, "stats.query_results@1", &[]), "entries");
        all.iter().map(|e| id(e, "record_status")).collect::<Vec<_>>()
    };
    assert_eq!(id(&ask(&base, "stats.register_catalog@1", &[("project", s("root:work/p"))]), "status"), "registered");
    assert_eq!(seen(), ["active", "active"]);
    ask(&base, "stats.reindex_catalog@1", &[]);
    assert_eq!(seen(), ["active", "active"]);
}

/// The catalog of the shared version before schema 4 (54f4681a3), with imported results. The first command makes
/// the new one of it, and it says the same of every result.
#[test]
fn a_catalog_of_schema_3_is_converted_by_the_first_command() {
    use fid_catalog::{Catalog, Mode};
    use fid_project::Uuid;
    let base = older("gdt-catalog-3", "rpt/catalog/schema_v3");
    let path = base.join("settings.sqlite");
    let e = Catalog::open(&path, Mode::ReadOnly).unwrap_err();
    assert!(e.to_string().contains("schema version 3"), "{e}");
    let done = ask(&base, "stats.register_catalog@1", &[("project", s("root:work/p"))]);
    let project = Uuid::parse(&id(&done, "project_id")).unwrap();
    assert_eq!(Catalog::open(&path, Mode::ReadOnly).unwrap().schema_version(), 4);
    let seen = || {
        let all = array(&ask(&base, "stats.query_results@1", &[]), "entries");
        let one = |e: &CValue| ["characteristic", "record_status", "record_id"].map(|k| id(e, k));
        all.iter().map(one).collect::<Vec<_>>()
    };
    let first = seen();
    assert_eq!(
        first.iter().map(|[c, st, _]| format!("{c} {st}")).collect::<Vec<_>>().join(", "),
        "C01 active, C01 active, C02 active, C02 active"
    );
    ask(&base, "stats.reindex_catalog@1", &[]);
    assert_eq!(seen(), first);
    // The results are those that the older program had.
    let old = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/catalog/schema_v3");
    let copy = base.join("again.sqlite");
    std::fs::copy(old.join("catalog.sqlite"), &copy).unwrap();
    let c = Catalog::open(&copy, Mode::ReadWrite).unwrap();
    for [_, _, record] in &first {
        assert!(c.entry(&project, &fid_catalog::CatalogText::new(record)).unwrap().is_some(), "{record}");
    }
}

/// The catalog says what the project says, also after an undo and a redo. The project is named to it in the
/// short way that every other command takes too.
#[test]
fn an_undone_check_does_not_count_in_the_catalog() {
    let c = case("gdt-pieces-catalog");
    let mut t = open(&c.base, true);
    piece(&mut t, &c, "Piece 1", 0.1);
    top(&mut t, &c, 0.002);
    drop(t);
    let ask = |command: &str, params: &[(&str, CValue)]| ask(&c.base, command, params);
    ask("stats.register_catalog@1", &[("project", s("root:work/p"))]);
    let catalogued = || {
        let seen = ask("stats.reindex_catalog@1", &[]);
        assert_eq!(id(&array(&seen, "per_project")[0], "status"), "AVAILABLE", "{seen:?}");
        let all = array(&ask("stats.query_results@1", &[]), "entries");
        let mut all: Vec<_> = all.iter().map(|e| (id(e, "record_id"), id(e, "record_status"))).collect();
        all.sort_unstable();
        all
    };
    let both = catalogued();
    assert_eq!(both.iter().map(|(_, status)| status.as_str()).collect::<Vec<_>>(), ["superseded", "active"]);
    ok(&mut open(&c.base, true), "journal.undo@1", &[]);
    assert_eq!(rows(&mut open(&c.base, true)).len(), 1);
    assert_eq!(catalogued(), [(both[0].0.clone(), "active".to_owned())]);
    ok(&mut open(&c.base, true), "journal.redo@1", &[]);
    assert_eq!(catalogued(), both);
}
