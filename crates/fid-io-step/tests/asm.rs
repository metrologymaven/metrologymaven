//! Acceptance criteria of spec node IO.CAD.STEP.ASM (AC-1 .. AC-4) and its other rules. The
//! fixtures are invented assemblies written by `fixtures/io/cad/step/asm/make_cases.py`; the
//! expected placements are worked out by hand from the frames in it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use fid_geo_frame::Rigid;
use fid_io_reg::{Budget, LimitRequest, Principal, UntrustedText};
use fid_io_step::asm::{IMPLICIT_PART, PLACEMENT_UNSUPPORTED};
use fid_io_step::{
    build_bodies, parse, read_products, resolve_header, AsmError, BrepBuild, BrepOptions, HeaderOptions, ProductTree,
};

fn text(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn read(text: &str) -> Result<(BrepBuild, ProductTree), AsmError> {
    let limits = LimitRequest::default().wall_ms(600_000);
    read_within(text, &mut Budget::new(Principal::Script, &limits).unwrap())
}

fn read_within(text: &str, budget: &mut Budget) -> Result<(BrepBuild, ProductTree), AsmError> {
    let file = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    let mut own = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let id = |n: u64| std::array::from_fn(|k| n.to_le_bytes().get(k).copied().unwrap_or(7));
    let brep = build_bodies(&file, &header, &BrepOptions::default(), &id, &mut own, &|| false).unwrap();
    let bodies = brep.bodies.iter().map(|b| b.entity).collect();
    read_products(&file, &header, &bodies, budget).map(|t| (brep, t))
}

fn entities(text: &str, start: &str) -> Vec<u64> {
    text.lines()
        .filter_map(|l| l.strip_prefix('#')?.split_once('='))
        .filter(|(_, r)| r.starts_with(start))
        .map(|(n, _)| n.parse().unwrap())
        .collect()
}

/// Where a placement puts a point, both in millimetres.
fn put(r: &Rigid, p: [f64; 3]) -> [f64; 3] {
    let (m, t) = (r.r(), r.t());
    [0, 1, 2].map(|i| ((m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2]) + t[i] * 1000.0 + 0.0).round_to(9))
}

trait RoundTo {
    fn round_to(self, digits: i32) -> f64;
}

impl RoundTo for f64 {
    fn round_to(self, digits: i32) -> f64 {
        let k = 10f64.powi(digits);
        (self * k).round() / k + 0.0
    }
}

fn name(t: &str) -> Option<UntrustedText> {
    Some(UntrustedText::new(t))
}

#[test]
fn ac1_two_uses_of_one_bolt() {
    let t = text("asm/two_bolts.stp");
    let (brep, tree) = read(&t).unwrap();
    let [plate, bolt] = entities(&t, "PRODUCT_DEFINITION(")[..] else { panic!() };
    let uses = entities(&t, "NEXT_ASSEMBLY_USAGE_OCCURRENCE");
    assert_eq!(tree.parts.keys().copied().collect::<Vec<_>>(), [plate, bolt]);
    assert_eq!((tree.parts[&plate].name.clone(), tree.parts[&bolt].name.clone()), (name("plate"), name("bolt")));
    assert_eq!(tree.parts[&bolt].id, name("B-1"));
    let got: Vec<(Vec<u64>, u64, [f64; 3])> =
        tree.instances.iter().map(|i| (i.path.clone(), i.part, i.placement.t())).collect();
    assert_eq!(
        got,
        [(vec![], plate, [0.0; 3]), (vec![uses[0]], bolt, [0.01, 0.0, 0.0]), (vec![uses[1]], bolt, [0.03, 0.0, 0.0])]
    );
    // One body, in its own coordinates: the file's times 0.001.
    let solids = entities(&t, "MANIFOLD_SOLID_BREP");
    assert_eq!((&tree.parts[&plate].bodies, &tree.parts[&bolt].bodies), (&vec![solids[0]], &vec![solids[1]]));
    let body = &brep.bodies.iter().find(|b| b.entity == solids[1]).unwrap().body;
    let allowed = [-2.0 * 0.001, 2.0 * 0.001];
    assert!(body.vertices().iter().all(|v| allowed.contains(&v.point()[0]) && allowed.contains(&v.point()[1])));
    assert!(body.vertices().iter().any(|v| v.point()[2] == 8.0 * 0.001));
    assert!(tree.skipped.is_empty());
}

#[test]
fn ac2_paths_and_placements_over_three_levels() {
    let t = text("asm/nested.stp");
    let (_, tree) = read(&t).unwrap();
    let [machine, arm, pin] = entities(&t, "PRODUCT_DEFINITION(")[..] else { panic!() };
    let [left, right, held] = entities(&t, "NEXT_ASSEMBLY_USAGE_OCCURRENCE")[..] else { panic!() };
    let got: Vec<(Vec<u64>, u64)> = tree.instances.iter().map(|i| (i.path.clone(), i.part)).collect();
    assert_eq!(
        got,
        [(vec![], machine), (vec![left], arm), (vec![left, held], pin), (vec![right], arm), (vec![right, held], pin)]
    );
    // The pin's foot (1,2,3) sits in the arm's frame at (0,0,50) with axes y, z, x; that
    // relation names the arm's representation first.
    let p = [10.0, 20.0, 30.0];
    assert_eq!(put(&tree.instances[2].placement, [1.0, 2.0, 3.0]), [0.0, 0.0, 50.0]);
    assert_eq!(put(&tree.instances[2].placement, p), [27.0, 9.0, 68.0]);
    assert_eq!(tree.instances[2].placement, tree.instances[4].placement);
    // The left arm is moved by 100 along x, the right one turned a quarter and moved.
    assert_eq!(put(&tree.instances[2].world, p), [127.0, 9.0, 68.0]);
    assert_eq!(put(&tree.instances[4].world, p), [-9.0, 227.0, 68.0]);
}

#[test]
fn ac3_a_mirrored_part_is_skipped() {
    let t = text("asm/mirror.stp");
    let (_, tree) = read(&t).unwrap();
    let [turned, mirrored, scaled, sheared] = entities(&t, "NEXT_ASSEMBLY_USAGE_OCCURRENCE")[..] else { panic!() };
    let skipped: Vec<_> = tree.skipped.iter().map(|s| (s.occurrence, s.cause)).collect();
    assert_eq!(skipped, [mirrored, scaled, sheared].map(|n| (n, PLACEMENT_UNSUPPORTED)));
    let paths: Vec<_> = tree.instances.iter().map(|i| i.path.clone()).collect();
    assert_eq!(paths, [vec![], vec![turned]]);
    assert_eq!(put(&tree.instances[1].placement, [1.0, 2.0, 3.0]), [5.0, 1.0, 3.0]);
}

#[test]
fn ac4_a_ring_of_parts_is_malformed() {
    let t = text("asm/cycle.stp");
    let e = read(&t).unwrap_err();
    assert_eq!(e.code(), "malformed");
    let AsmError::Malformed { at, what: "assembly_cycle" } = e else { panic!("{e:?}") };
    assert!(entities(&t, "NEXT_ASSEMBLY_USAGE_OCCURRENCE").contains(&at));
}

#[test]
fn req5_bodies_without_products_are_one_part() {
    let t = text("brep/variants.stp");
    let (brep, tree) = read(&t).unwrap();
    assert_eq!(tree.parts.keys().copied().collect::<Vec<_>>(), [IMPLICIT_PART]);
    assert_eq!(tree.parts[&IMPLICIT_PART].bodies.len(), brep.bodies.len());
    assert_eq!((tree.instances.len(), tree.instances[0].world), (1, Rigid::IDENTITY));
}

#[test]
fn mapped_items_place_a_representation() {
    let t = text("asm/mapped.stp");
    let (_, tree) = read(&t).unwrap();
    let [screw, outer] = entities(&t, "ADVANCED_BREP_SHAPE_REPRESENTATION")[..] else { panic!() };
    let [one, two] = entities(&t, "MAPPED_ITEM")[..] else { panic!() };
    assert_eq!(tree.parts[&screw].name, name("screw"));
    let got: Vec<_> = tree.instances.iter().map(|i| (i.path.clone(), i.part)).collect();
    assert_eq!(got, [(vec![], outer), (vec![one], screw), (vec![two], screw)]);
    assert_eq!(put(&tree.instances[1].placement, [5.0, 0.0, 0.0]), [10.0, 0.0, 0.0]);
    assert_eq!(put(&tree.instances[2].placement, [6.0, 2.0, 3.0]), [-2.0, 21.0, 3.0]);
}

/// A second representation of the same solid that no product has.
#[test]
fn a_body_of_a_product_is_no_second_part() {
    let t = text("asm/two_bolts.stp");
    let (_, before) = read(&t).unwrap();
    let rep = entities(&t, "ADVANCED_BREP_SHAPE_REPRESENTATION")[0];
    let line = t.lines().find(|l| l.starts_with(&format!("#{rep}="))).unwrap();
    let again = line.replacen(&format!("#{rep}="), "#99001=", 1);
    let (_, after) = read(&t.replacen(line, &format!("{line}\n{again}"), 1)).unwrap();
    assert_eq!(after, before);
}

/// A saved view shows the part again. That is not a second part.
#[test]
fn a_view_of_a_part_is_no_part() {
    let t = text("asm/mapped.stp");
    let (_, before) = read(&t).unwrap();
    let [screw, _] = entities(&t, "ADVANCED_BREP_SHAPE_REPRESENTATION")[..] else { panic!() };
    let line = t.lines().find(|l| l.starts_with(&format!("#{screw}="))).unwrap();
    let context = line.rsplit(',').next().unwrap();
    let map = entities(&t, "REPRESENTATION_MAP")[0];
    let map = t.lines().find(|l| l.starts_with(&format!("#{map}="))).unwrap();
    let origin = map.split(['(', ',']).nth(1).unwrap();
    let view = format!(
        "#99001=MAPPED_ITEM('',#99002,{origin});\n#99002=REPRESENTATION_MAP({origin},#{screw});\n\
         #99003=(DRAUGHTING_MODEL()REPRESENTATION('Top',(#99001),{context}SHAPE_REPRESENTATION());\n{line}"
    );
    let (_, after) = read(&t.replacen(line, &view.replace(");SHAPE", ")SHAPE"), 1)).unwrap();
    assert_eq!(after, before);
}

#[test]
fn an_occurrence_of_no_product_is_malformed() {
    let t = text("asm/two_bolts.stp");
    let [plate, bolt] = entities(&t, "PRODUCT_DEFINITION(")[..] else { panic!() };
    let wrong = t.replacen(&format!("'',#{plate},#{bolt},$"), &format!("'',#{plate},#1,$"), 1);
    assert_ne!(wrong, t);
    assert_eq!(read(&wrong).unwrap_err().code(), "malformed");
    // Without its placement an occurrence is listed, not put at the origin.
    let use_1 = entities(&t, "NEXT_ASSEMBLY_USAGE_OCCURRENCE")[0];
    let line = t.lines().find(|l| l.contains("=CONTEXT_DEPENDENT_SHAPE_REPRESENTATION")).unwrap();
    let (_, tree) = read(&t.replacen(line, "", 1)).unwrap();
    assert_eq!((tree.skipped[0].occurrence, tree.skipped[0].cause), (use_1, "placement_missing"));
    assert_eq!(tree.skipped[0].bodies, 1);
    assert_eq!(tree.instances.len(), 2);
}

/// Parts one above the other, each of the last `twice` levels holding the next part twice.
fn tower(levels: usize, twice: usize) -> String {
    use std::fmt::Write as _;
    let ring = text("asm/cycle.stp");
    let (head, rest) = ring.split_once("#8=PRODUCT").unwrap();
    let context = &rest[rest.find("#9001=").unwrap()..];
    let mut out = head.to_string();
    let part = |i: usize| 10_000 + 10 * i;
    for i in 0..levels {
        let n = part(i);
        let _ = writeln!(
            out,
            "#{}=PRODUCT('p','p','',(#2));#{}=PRODUCT_DEFINITION_FORMATION('','',#{});#{}=PRODUCT_DEFINITION('design','',#{},#3);\
             #{}=PRODUCT_DEFINITION_SHAPE('','',#{});#{}=SHAPE_REPRESENTATION('p',(#7),#9005);#{}=SHAPE_DEFINITION_REPRESENTATION(#{},#{});",
            n, n + 1, n, n + 2, n + 1, n + 3, n + 2, n + 4, n + 5, n + 3, n + 4
        );
    }
    let _ = writeln!(out, "#8=ITEM_DEFINED_TRANSFORMATION('','',#7,#7);");
    let mut n = 1_000_000;
    for i in 1..levels {
        let (above, below) = (part(i - 1), part(i));
        for _ in 0..if i + twice >= levels { 2 } else { 1 } {
            let _ = writeln!(
                out,
                "#{n}=NEXT_ASSEMBLY_USAGE_OCCURRENCE('u','u','',#{},#{},$);#{}=PRODUCT_DEFINITION_SHAPE('','',#{n});\
                 #{}=(REPRESENTATION_RELATIONSHIP('','',#{},#{})REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#8)SHAPE_REPRESENTATION_RELATIONSHIP());\
                 #{}=CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{},#{});",
                above + 2, below + 2, n + 1, n + 2, below + 4, above + 4, n + 3, n + 2, n + 1
            );
            n += 10;
        }
    }
    out + context
}

/// A small file that stands for millions of parts is refused before it takes much memory, and every
/// instance counts against the limits of the import.
#[test]
fn a_small_file_with_countless_instances_is_refused_early() {
    let (_, tree) = read(&tower(12, 10)).unwrap();
    assert_eq!(tree.instances.len(), 2 + (2..=1024).filter(|n: &usize| n.is_power_of_two()).sum::<usize>());

    let bomb = tower(250, 25);
    assert!(bomb.len() < 250_000, "{}", bomb.len());
    assert_eq!(read(&bomb).unwrap_err().code(), "limit_exceeded");
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    if let Some(peak) = status.lines().find(|l| l.starts_with("VmHWM")) {
        let kib: u64 = peak.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(kib < 512 << 10, "{peak}");
    }

    let small = LimitRequest::default().alloc(100_000);
    let refused = read_within(&tower(12, 10), &mut Budget::new(Principal::Script, &small).unwrap()).unwrap_err();
    assert_eq!(refused, AsmError::LimitExceeded { bound: "alloc" });
}
