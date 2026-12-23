//! IO.CAD.IGES.ENT AC-12: no input makes the mapper panic, every directory entry has one fate,
//! and every body decodes.
//!
//! The first byte chooses. Even: the rest is a file. Odd: the rest changes parameters and
//! directory entries of one of the project's files, so that the changes get past the parser.
#![no_main]

use fid_io_iges::ent::{build, EntOptions, Fate};
use fid_io_iges::{parse_with, IgesFile, IgesParam, ParseOptions};
use fid_io_reg::{Budget, LimitRequest, Principal};
use libfuzzer_sys::fuzz_target;

const FILES: [&[u8]; 16] = [
    include_bytes!("../../../../fixtures/io/cad/iges/ent/cube_split.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/cube_void.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/capsule.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/ring_inside.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/ball_drilled.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/pin_bounded.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/pin_offset.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/top_net.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/top_spline.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/curve_types.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/solid_void.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/solid_mirrored.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/trimmed_in_parameters.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/ent/ball_and_torus.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/occt/cylinder_half__faces.igs"),
    include_bytes!("../../../../fixtures/io/cad/iges/occt/sphere_octant__brep.igs"),
];

fn budget() -> Option<Budget> {
    let limits = LimitRequest::default().bytes(1 << 20).elements(1 << 18).alloc(256 << 20).wall_ms(2_000);
    Budget::new(Principal::Script, &limits).ok()
}

fn check(file: &IgesFile) {
    let Some(mut budget) = budget() else { return };
    let Ok(got) = build(file, &EntOptions::default(), &|n| [n as u8; 16], &mut budget, &|| false) else { return };
    assert!(got.fates.keys().eq(file.directory.keys()));
    for (de, f) in &got.fates {
        match *f {
            Fate::Body(i) => assert!(i < got.bodies.len()),
            Fate::Curve(i) => assert!(i < got.curves.len()),
            Fate::Point(i) => assert_eq!(got.points[i].entity, *de),
            Fate::LeftOut(i) => assert_eq!(got.left_out[i].entity, *de),
            Fate::Companion => {}
        }
    }
    for b in &got.bodies {
        let bytes = fid_geo_cad::encode(&b.built.body);
        assert_eq!(fid_geo_cad::decode(&bytes).as_ref(), Ok(&b.built.body));
    }
}

/// Four bytes: entity, parameter, what to do, with what.
fn change(file: &mut IgesFile, [e, p, how, with]: [u8; 4]) {
    const VALUES: [f64; 12] = [0.0, -1.0, 1e-9, 1e-7, 1e300, -1e300, 5e-324, 0.5, 3.0, 1e6, 6.283185307179586, 10.0];
    let numbers: Vec<u32> = file.directory.keys().copied().collect();
    let pick = |k: usize| numbers.get(k % numbers.len().max(1)).copied().unwrap_or(1);
    let (de, other) = (pick(usize::from(e)), pick(usize::from(with)));
    let value = VALUES[usize::from(with) % VALUES.len()];
    let kind = file.directory.get(&other).map_or(0, |o| o.entity_type);
    if how >= 224 {
        let Some(d) = file.directory.get_mut(&de) else { return };
        match how % 6 {
            0 => d.transform = other as i32,
            1 => d.form = i32::from(with) - 2,
            2 => d.status.blank = with % 2,
            3 => d.status.subordinate = with % 4,
            4 => d.entity_type = kind,
            _ => d.status.entity_use = with % 7,
        }
        return;
    }
    let Some(all) = file.params.get_mut(&de) else { return };
    let i = usize::from(p) % all.len().max(1);
    let Some(x) = all.get_mut(i) else { return };
    match how % 8 {
        0 => *x = IgesParam::Int(i64::from(other)),
        1 => {
            all.remove(i);
        }
        2 => {
            let x = x.clone();
            all.insert(i, x);
        }
        3 => all.truncate(i),
        4 => *x = IgesParam::Default,
        5 => *x = IgesParam::Int(i64::from(with) - 8),
        6 => {
            if let Some(v) = IgesParam::real(value) {
                *x = v;
            }
        }
        _ => {
            if let Some(v) = x.as_f64().and_then(|a| IgesParam::real(a + value)) {
                *x = v;
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else { return };
    let Some(mut limits) = budget() else { return };
    if first % 2 == 0 {
        if let Ok(file) = parse_with(rest, &mut limits, &ParseOptions::default()) {
            check(&file);
        }
        return;
    }
    let part = FILES[usize::from(first / 2) % FILES.len()];
    let Ok(mut file) = parse_with(part, &mut limits, &ParseOptions::default()) else { return };
    for c in rest.chunks_exact(4).take(6) {
        change(&mut file, [c[0], c[1], c[2], c[3]]);
    }
    check(&file);
});
