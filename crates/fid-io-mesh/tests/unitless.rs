//! The unit of a file that cannot say it: an export without `unit` is in millimetres and says so, and an
//! entry from the time when it was metres still gives the file of that time.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::{obj, ply, stl, BuiltGeometry, MeshBuilder, SourcePrecision};
use fid_io_reg::env::export::{ExportEnv, ExportEvent, ExportParams, ExportRun, SourceRef};
use fid_io_reg::roots::{RootAccess, RootId, RootSet};
use fid_io_reg::{Budget, LimitRequest, Position, Principal, Registry};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::path::PathBuf;

const SAID: &str = "written in millimetres; the format does not say its unit";

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("fid-unitless-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
    fn roots(&self) -> RootSet {
        let mut roots = RootSet::new();
        roots.insert(RootId::new("out").unwrap(), RootAccess::Export, self.0.clone());
        roots
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}
fn sha(bytes: &[u8]) -> Digest {
    Digest::from_bytes(Sha256::digest(bytes).into())
}
/// One triangle with legs of 25.4 mm.
fn triangle() -> BuiltGeometry {
    let (mut b, at) = (budget(), Position::byte(0));
    let mut made = MeshBuilder::new(SourcePrecision::F64);
    for p in [[0., 0., 0.], [0.0254, 0., 0.], [0., 0.0254, 0.]] {
        made.push_vertex(p, &mut b, at).unwrap();
    }
    made.push_face_u64([0, 1, 2], &mut b, at).unwrap();
    made.build(FrameRef::from_bytes([0; 16]), &mut b, at).unwrap()
}

/// What an ending is written with: the options, the text of its largest number in millimetres, metres and
/// inches, and how to read the file back.
fn check<S>(ending: &str, options: &str, command: &dyn ExportRun<S>, source: &S, numbers: [&str; 3]) {
    let mut reg = Registry::new();
    fid_io_mesh::register(&mut reg).unwrap();
    let folder = Folder::new(ending);
    let roots = folder.roots();
    let env = ExportEnv::new(&reg, &roots, Principal::Agent);
    let of = SourceRef::One("11111111-2222-5333-8444-555555555555".into());
    let write = |name: &str, unit: &str| {
        let mut params = ExportParams::new(of.clone(), None, &format!("root://out/{name}.{ending}"));
        params.options = parse(format!("{{{options}{unit}}}").as_bytes()).unwrap();
        let placed = command.prepare(&env, &params, source).unwrap().place().unwrap();
        let text = std::fs::read_to_string(folder.0.join(format!("{name}.{ending}"))).unwrap();
        (text, placed.report, placed.event)
    };
    let holds = |text: &str, number: &str| text.split_whitespace().any(|w| w == number);

    // Without a choice, and with it.
    let (text, report, event) = write("plain", "");
    assert!(holds(&text, numbers[0]) && !holds(&text, numbers[1]), "{text}");
    assert_eq!((report.notes(), report.warnings_total()), (&[SAID.to_string()][..], 0));
    assert!(to_canonical_bytes(&event.options).unwrap().windows(11).any(|w| w == br#""unit":"mm""#));
    let (text, report, _) = write("inch", r#","unit":"in""#);
    assert!(holds(&text, numbers[2]), "{text}");
    assert_eq!(report.notes(), ["written in inches; the format does not say its unit"]);

    let replayed = |event: &ExportEvent| {
        std::fs::remove_file(folder.0.join(format!("plain.{ending}"))).unwrap();
        let outcome = command.replay(&env, event, source).unwrap();
        (outcome, std::fs::read_to_string(folder.0.join(format!("plain.{ending}"))).unwrap())
    };
    let (outcome, _) = replayed(&event);
    assert_eq!(outcome, ReplayOutcome::Identical);

    // The entry of the same command from before: no unit in its options, metres, and a warning.
    let (metres, ..) = write("metres", r#","unit":"m""#);
    let mut old = event;
    let CValue::Obj(kept) = &mut old.options else { panic!() };
    kept.remove("unit").unwrap();
    (old.sha256, old.bytes) = (sha(metres.as_bytes()), metres.len() as u64);
    let format = old.format.as_str();
    let report = format!(
        r#"{{"bytes":"{}","format":"{format}","lossy":[],"sha256":"{}","target":"root://out/plain.{ending}","warnings":[{{"code":"unit_assumed","detail":{{"text":"m: the file does not hold its unit, and none was chosen","truncated":false}},"pos":null}}],"warnings_total":"1"}}"#,
        old.bytes, old.sha256
    );
    old.report_sha256 = sha(report.as_bytes());
    let (outcome, text) = replayed(&old);
    assert!(holds(&text, numbers[1]), "{text}");
    assert_eq!((outcome, text), (ReplayOutcome::Identical, metres));
}

#[test]
fn a_file_without_a_unit_is_in_millimetres_and_an_older_entry_in_metres() {
    let both = triangle();
    let BuiltGeometry::Mesh(built) = &both else { panic!() };
    let mesh: &Mesh = &built.mesh;
    let ascii = r#""encoding":"ascii""#;
    let numbers = ["25.4", "0.0254", "1"];
    check("obj", r#""normals":false"#, &obj::export_mesh_obj_command().unwrap(), mesh, numbers);
    check("ply", ascii, &ply::export_mesh_ply_command().unwrap(), &both, numbers);
    // 25.4 is no number of 32 bits, and a warning tells of the rounding: a leg of 0.0625 m is.
    let at = |p: [f64; 3]| p.map(|v| v / 0.0254 * 0.0625);
    let points: Vec<[f64; 3]> = (0..3).map(|i| at(mesh.vertex(i).unwrap())).collect();
    let mesh = Mesh::from_points(FrameRef::from_bytes([0; 16]), &points, &[[0, 1, 2]]).unwrap();
    check("stl", ascii, &stl::export_mesh_stl_command().unwrap(), &mesh, ["62.5", "0.0625", "2.46063"]);
}

/// A default that nothing else in the program shares would be a trap.
#[test]
fn the_writers_have_the_same_default() {
    let units = [
        stl::StlExportOptions::default().unit,
        obj::ObjExportOptions::default().unit,
        ply::PlyExportOptions::default().unit,
    ];
    assert_eq!(units, [LengthUnit::Mm; 3]);
}
