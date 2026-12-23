#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use fid_geo_frame::LengthUnit;
use fid_io_mesh::tmf::*;
use fid_io_reg::{
    env::{
        export::ExportEnv,
        import::{register_import_events, ImportEnv, ImportRun, Reader},
    },
    prov::{PrincipalCommit, PrincipalKind},
    Budget, Principal, Registry, RootAccess, RootId, RootSet,
};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, Uuid};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf")
}
fn budget() -> Budget {
    Budget::new(Principal::Script, &Default::default()).unwrap()
}
fn load(name: &str) -> TmfResult<Model> {
    read(&fs::read(dir().join(format!("{name}.3mf"))).unwrap(), None, false, &mut budget())
}
#[test]
fn packages() {
    let model = load("cube_mm").unwrap();
    assert_eq!(model.unit, LengthUnit::Mm);
    let counts = model.items[0].geometry.counts;
    assert_eq!((counts.vertices, counts.faces), (8, 12));
    assert_eq!(load("cube_inch").unwrap().items[0].geometry.mesh.vertex(1), Some([0.0254, 0., 0.]));
    let mut limits = budget();
    let bomb = read(&fs::read(dir().join("bomb.3mf")).unwrap(), None, false, &mut limits).unwrap_err();
    assert_eq!((bomb.code, bomb.limit), ("limit_exceeded", Some("compression_ratio")));
    assert!(limits.alloc_used() < 1 << 20);
    assert_eq!(load("doctype").unwrap_err().code, "xml_forbidden_construct");
    assert_eq!(load("cycle").unwrap_err().code, "malformed");
    let optional = load("optional").unwrap();
    assert_eq!(optional.ignored_extensions, 1);
    assert_eq!(optional.items.len(), 1);
    let pair = load("two_items_transformed").unwrap();
    assert_eq!(pair.items.len(), 2);
    assert_eq!(pair.items[0].frames[0][9], 0.01);
    assert_eq!(pair.items[1].frames[0][10], 0.015);
    assert_eq!(pair.items[0].geometry.mesh.vertex(1), Some([0.001, 0., 0.]));
    assert_eq!(pair.items[1].geometry.mesh.vertex(1), Some([0.001, 0., 0.]));
    let component = load("component").unwrap();
    assert_eq!(component.items[0].frames, vec![pair.items[1].frames[0], pair.items[0].frames[0]]);
    for input in [model, pair, component] {
        let bytes = write(&input.items, None).unwrap();
        assert_eq!(write(&input.items, None).unwrap(), bytes);
        let reread = read(&bytes, None, false, &mut budget()).unwrap();
        for (a, b) in input.items.iter().zip(reread.items) {
            assert_eq!(a.frames, b.frames);
            for i in 0..a.geometry.mesh.vertex_count() {
                for (x, y) in a.geometry.mesh.vertex(i).unwrap().into_iter().zip(b.geometry.mesh.vertex(i).unwrap()) {
                    assert!(x.to_bits().abs_diff(y.to_bits()) <= 1);
                }
            }
        }
    }
}
/// Fields of 64 bits are read in a small file too: before the parts, in the directory and at the end.
#[test]
fn zip64() {
    let cube = load("cube_mm").unwrap();
    let same = |model: Model| assert_eq!(model.items[0].geometry.mesh, cube.items[0].geometry.mesh);
    same(load("zip64").unwrap());

    // The end of the same file written the other way: a record of 64 bits, a pointer to it, and the old
    // record with all ones in the fields that moved.
    let file = fs::read(dir().join("zip64.3mf")).unwrap();
    let (body, end) = file.split_at(file.len() - 22);
    let field = |at: usize| u32::from_le_bytes(end[at..at + 4].try_into().unwrap()) as u64;
    let (count, size, start) = (u16::from_le_bytes([end[10], end[11]]) as u64, field(12), field(16));
    let wide = |count: u64, start: u64| {
        let mut out = body.to_vec();
        let at = out.len() as u64;
        out.extend(b"PK\x06\x06");
        out.extend(44u64.to_le_bytes());
        out.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for value in [count, count, size, start] {
            out.extend(value.to_le_bytes());
        }
        out.extend(b"PK\x06\x07\0\0\0\0");
        out.extend(at.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend([0xff; 12]);
        out.extend([0, 0]);
        out
    };
    let open = |bytes: &[u8]| read(bytes, None, false, &mut budget());
    same(open(&wide(count, start)).unwrap());
    for broken in [wide(count + 1, start), wide(count, start + 1), wide(u64::MAX, start), wide(count, u64::MAX)] {
        assert!(open(&broken).is_err());
    }
    // Cut or changed anywhere, it is an answer and not a crash.
    let good = wide(count, start);
    for at in 0..good.len() {
        let mut bytes = good.clone();
        bytes[at] ^= 0xff;
        let _ = open(&bytes);
        let _ = open(&good[..at]);
    }
}
/// A ZIP file with these parts, not compressed.
fn zip(parts: &[(&str, &str)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, text) in parts {
        let offset = out.len() as u32;
        let mut fields = [20u16, 0, 0, 0, 33].map(u16::to_le_bytes).concat();
        let size = text.len() as u32;
        fields.extend([crc32fast::hash(text.as_bytes()), size, size].map(u32::to_le_bytes).concat());
        fields.extend([name.len() as u16, 0].map(u16::to_le_bytes).concat());
        out.extend([b"PK\x03\x04", fields.as_slice(), name.as_bytes(), text.as_bytes()].concat());
        central.extend(
            [b"PK\x01\x02\x14\0", fields.as_slice(), &[0; 10], &offset.to_le_bytes(), name.as_bytes()].concat(),
        );
    }
    let (at, count) = (out.len() as u32, parts.len() as u16);
    out.extend(&central);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([count, count].map(u16::to_le_bytes).concat());
    out.extend([central.len() as u32, at].map(u32::to_le_bytes).concat());
    out.extend([0, 0]);
    out
}
/// A plate of n x n points, placed `times` times.
fn plate(n: usize, times: usize) -> Vec<u8> {
    let vertex = |i: usize| format!(r#"<vertex x="{}" y="{}" z="0"/>"#, i % n, i / n);
    let vertices: String = (0..n * n).map(vertex).collect();
    let cell = |a: usize| {
        let (b, c, d) = (a + 1, a + n + 1, a + n);
        format!(r#"<triangle v1="{a}" v2="{b}" v3="{c}"/><triangle v1="{a}" v2="{c}" v3="{d}"/>"#)
    };
    let triangles: String = (0..n * (n - 1)).filter(|a| a % n + 1 < n).map(cell).collect();
    let items = r#"<item objectid="1"/>"#.repeat(times);
    let model = format!(
        r#"<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh></object></resources><build>{items}</build></model>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/a.model" Id="r" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;
    zip(&[("_rels/.rels", rels), ("3D/a.model", &model)])
}
#[test]
fn registered() {
    let mut reg = Registry::new();
    register(&mut reg).unwrap();
    // 3MF and the fidelity score, and an import and an export for each of STL, PLY and OBJ.
    assert_eq!(fid_io_mesh::command_defs().unwrap().len(), 9);
    let reader = import_command().unwrap();
    let p = Uuid::parse("018ee362-73fa-7000-8000-000000000001").unwrap();
    let out = std::env::temp_dir().join(format!("fid-tmf-{}", std::process::id()));
    fs::create_dir(&out).unwrap();
    let mut roots = RootSet::new();
    roots.insert(RootId::new("in").unwrap(), RootAccess::Import, dir());
    roots.insert(RootId::new("out").unwrap(), RootAccess::Export, &out);
    roots.insert(RootId::new("made").unwrap(), RootAccess::Import, &out);
    let mut types = ElementTypeRegistry::new();
    types
        .register(ElementTypeDef::new("geo.mesh", fid_canon::parse(br#"{"type":"object"}"#).unwrap(), "mesh").unwrap())
        .unwrap();
    register_import_events(&mut types, &[reader.id()]).unwrap();
    let tree = Tree::new(p, Arc::new(types)).unwrap();
    let commitment =
        PrincipalCommit { kind: PrincipalKind::Agent, commit: fid_canon::Digest([1; 32]), on_behalf_of_commit: None };
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, commitment, &tree, p);
    let parse = |s: &str| fid_canon::parse(s.as_bytes()).unwrap();
    let input = |s: &str| prepare(&env, &parse(s), None);
    let plan = input(r#"{"source":"root://in/cube_mm.3mf"}"#).unwrap();
    let event = String::from_utf8(plan.event().to_json().unwrap()).unwrap();
    assert!(event.contains("\"mm\""));
    assert_eq!(reader.replay(&env, plan.event(), plan.events()).unwrap(), fid_replay::ReplayOutcome::Identical);
    assert_eq!(input(r#"{"source":"root://in/cube_mm.3mf","unit":"in"}"#).unwrap_err().code, "unit_conflict");
    assert_eq!(input(r#"{"source":"root://in/doctype.3mf"}"#).unwrap_err().code, "xml_forbidden_construct");
    assert_eq!(input(r#"{"source":"root://in/bomb.3mf"}"#).unwrap_err().limit, Some("compression_ratio"));
    let denied =
        fid_io_reg::env::import::ImportParams::from_value(&parse(r#"{"source":"root://in/bomb.3mf"}"#), false).unwrap();
    let error = reader.prepare(&env, &denied, None).unwrap_err();
    assert_eq!(error.code(), "limit_exceeded");
    assert!(error.to_string().contains("compression_ratio"));
    // What the size of the file bounds: a payload may have more than one blob, but a small file that
    // places its mesh again and again is refused.
    fs::write(out.join("large.3mf"), plate(450, 1)).unwrap();
    fs::write(out.join("again.3mf"), plate(100, 1000)).unwrap();
    let mut made = RootSet::new();
    made.insert(RootId::new("in").unwrap(), RootAccess::Import, &out);
    let own = ImportEnv::new(&reg, &made, Principal::Agent, commitment, &tree, p);
    let large = prepare(&own, &parse(r#"{"source":"root://in/large.3mf"}"#), None).unwrap();
    assert_eq!(large.event().entities.len(), 1);
    let again = prepare(&own, &parse(r#"{"source":"root://in/again.3mf"}"#), None).unwrap_err();
    assert_eq!((again.code, again.limit), ("limit_exceeded", Some("alloc")));
    // A cube that is inside out is turned round, and is then the same mesh.
    let mut item = load("cube_mm").unwrap().items.remove(0);
    fs::write(out.join("right.3mf"), write(std::slice::from_ref(&item), Some(LengthUnit::Mm)).unwrap()).unwrap();
    let mut built = (*item.geometry).clone();
    let faces = built.mesh.triangles().map(|[a, b, c]| [a, c, b]).collect::<Vec<_>>();
    let (vertices, attrs) = (built.mesh.vertices().clone(), built.mesh.vertex_attrs().clone());
    built.mesh = fid_geo_types::Mesh::new(built.mesh.frame(), vertices, attrs, faces).unwrap();
    item.geometry = Arc::new(built);
    fs::write(out.join("turned.3mf"), write(&[item], Some(LengthUnit::Mm)).unwrap()).unwrap();
    let [right, turned] = ["right", "turned"].map(|name| {
        let mut stored = fid_io_reg::env::import::MemoryBlobs::default();
        let source = parse(&format!(r#"{{"source":"root://in/{name}.3mf"}}"#));
        let plan = prepare(&own, &source, Some(&mut stored)).unwrap();
        // The mesh is by far the largest of what is stored.
        let mesh = stored.blobs.into_values().max_by_key(Vec::len).unwrap();
        (format!("{:?}", plan.report().to_cvalue()).contains("mesh_turned"), mesh)
    });
    assert_eq!((right.0, turned.0), (false, true));
    assert_eq!(right.1, turned.1);
    // One in doubt is refused, with the way on.
    let mut item = load("cube_mm").unwrap().items.remove(0);
    let mut built = (*item.geometry).clone();
    let mesh = &built.mesh;
    let faces = mesh.triangles().map(|[a, b, c]| [a, c, b]).chain(mesh.triangles().map(|t| t.map(|v| v + 8))).collect();
    let points: Vec<_> =
        (0..16).map(|i| mesh.vertex(i % 8).unwrap().map(|x| if i < 8 { x } else { 3. * x + 1. })).collect();
    let faces: Vec<_> = faces;
    built.mesh = fid_geo_types::Mesh::from_points(mesh.frame(), &points, &faces).unwrap();
    item.geometry = Arc::new(built);
    fs::write(out.join("doubt.3mf"), write(&[item], Some(LengthUnit::Mm)).unwrap()).unwrap();
    let e = prepare(&own, &parse(r#"{"source":"root://in/doubt.3mf"}"#), None).unwrap_err();
    let text = e.text.unwrap();
    assert!(e.code == "mesh_inside_out" && text.contains("1 of 2 shells") && text.contains("`flip`: false"), "{text}");
    // The record keeps what the caller decided, so that a replay does the same.
    for flip in [true, false] {
        let source = parse(&format!(r#"{{"source":"root://in/turned.3mf","flip":{flip}}}"#));
        let event = prepare(&own, &source, None).unwrap().event().to_json().unwrap();
        assert!(String::from_utf8(event).unwrap().contains(&format!(r#""flip":{flip}"#)));
    }
    // 8 points and 12 triangles.
    assert!(right.1.len() >= 8 * 24 + 12 * 12, "{}", right.1.len());
    let many = vec![load("cube_mm").unwrap().items.remove(0); 1001];
    fs::write(out.join("many.3mf"), write(&many, Some(LengthUnit::Mm)).unwrap()).unwrap();
    let many = fid_io_reg::env::import::ImportParams::from_value(&parse(r#"{"source":"root://made/many.3mf"}"#), false);
    let error = reader.prepare(&env, &many.unwrap(), None).unwrap_err();
    assert_eq!(error.code(), "too_many_objects");
    assert!(error.to_string().contains("places its objects 1001 times"), "{error}");
    let plan = input(r#"{"source":"root:in/cube_mm.3mf","unit":"in","override_unit":true}"#).unwrap();
    assert!(String::from_utf8(plan.event().to_json().unwrap()).unwrap().contains("\"override\""));
    plan.commit(&mut tree.clone()).unwrap();
    let override_value = parse(r#"{"override_unit":true}"#);
    assert!(!fid_io_mesh::stl::StlReader::new().unwrap().override_unit(&override_value));
    assert!(!fid_io_mesh::ply::PlyReader::new().unwrap().override_unit(&override_value));
    let export = ExportEnv::new(&reg, &roots, Principal::Agent);
    let item = load("cube_mm").unwrap().items.remove(0);
    let meshes = BTreeMap::from([(p.to_string(), item)]);
    let values =
        parse(r#"{"meshes":["018ee362-73fa-7000-8000-000000000001"],"target":"root://out/model.3mf","unit":"mm"}"#);
    run_export(&export, &values, &meshes).unwrap();
    assert_eq!(
        read(&fs::read(out.join("model.3mf")).unwrap(), None, false, &mut budget()).unwrap().items[0]
            .geometry
            .counts
            .faces,
        12
    );
    fs::remove_dir_all(&out).unwrap();
}
/// A small package that stands for millions of parts is refused before it takes much memory.
#[test]
fn components_do_not_multiply_without_limit() {
    let mut limits = budget();
    let e = read(&fs::read(dir().join("component_bomb.3mf")).unwrap(), None, false, &mut limits).unwrap_err();
    assert_eq!((e.code, e.limit), ("limit_exceeded", Some("elements")));
    assert!(limits.alloc_used() < 512 << 20, "{}", limits.alloc_used());
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    if let Some(peak) = status.lines().find(|l| l.starts_with("VmHWM")) {
        let kib: u64 = peak.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(kib < 512 << 10, "{peak}");
    }
}
/// The archive with the checks of its parts worked out again. The parts are stored as they are.
fn resealed(mut file: Vec<u8>) -> Vec<u8> {
    let number = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let (mut at, mut checks) = (0, Vec::new());
    while file[at..].starts_with(b"PK\x03\x04") {
        let names = number(&file, at + 26);
        let from = at + 30 + (names & 0xffff) as usize + (names >> 16) as usize;
        let to = from + number(&file, at + 18) as usize;
        checks.push(crc32fast::hash(&file[from..to]).to_le_bytes());
        file[at + 14..at + 18].copy_from_slice(checks.last().unwrap());
        at = to;
    }
    for check in checks {
        assert!(file[at..].starts_with(b"PK\x01\x02"));
        file[at + 16..at + 20].copy_from_slice(&check);
        at += 46 + [28, 30, 32].map(|i| (number(&file, at + i) & 0xffff) as usize).iter().sum::<usize>();
    }
    file
}
/// A refusal says what is wrong and what to do, and a file without a unit is said to be in millimetres.
#[test]
fn a_refusal_says_what_is_wrong() {
    // `write` stores the parts as they are, so a text of the same length can take the place of another.
    let good = write(&load("cube_mm").unwrap().items, Some(LengthUnit::Mm)).unwrap();
    let open = |bytes: &[u8]| read(bytes, None, false, &mut budget());
    assert!(open(&good).unwrap().unit_given);
    let with = |from: &str, to: &str| {
        assert_eq!(from.len(), to.len());
        let at = good.windows(from.len()).position(|w| w == from.as_bytes()).unwrap();
        let mut file = good.clone();
        file[at..at + to.len()].copy_from_slice(to.as_bytes());
        resealed(file)
    };
    for (file, holds) in [
        (with("\"millimeter\"", "\"furlongish\""), "gives its lengths in \"furlongish\""),
        (with("objectid=\"1\"", "objectid=\"9\""), "places the object 9, which is not in it"),
        (with("v1=\"0\"", "v1=\"9\""), "names the point 9, and the object has 8 points"),
        (with("x=\"0\"", "x=\",\""), "\",\" stands where a number should be"),
        (good[..good.len() / 2].to_vec(), "the end of the file is missing"),
        (b"not a 3MF file, and far too short".to_vec(), "the end of the file is missing"),
        (fs::read(dir().join("cycle.3mf")).unwrap(), "contains itself"),
    ] {
        let e = open(&file).unwrap_err();
        let text = e.text.clone().unwrap_or_default();
        assert!(
            e.code == "malformed" && text.contains(holds) && text.contains("xport") && text.contains("again"),
            "{holds}: {e:?}"
        );
    }
    let bare = open(&with("unit=\"millimeter\"", "                 ")).unwrap();
    assert!(!bare.unit_given && bare.unit == LengthUnit::Mm);
}
