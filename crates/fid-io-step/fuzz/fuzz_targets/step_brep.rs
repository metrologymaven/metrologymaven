//! IO.CAD.STEP.BREP AC-8: no input makes the reader panic, and every body it returns decodes.
//!
//! The first byte chooses. Even: the rest is a file. Odd: the rest changes parameters of one of
//! the parts in `fixtures/io/cad/step/brep`, so that the changes get past the parser.
#![no_main]

use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::brep::BrepOptions;
use fid_io_step::{build_bodies, parse_with, resolve_header, HeaderOptions, P21File, Param, ParseOptions};
use libfuzzer_sys::fuzz_target;

const PARTS: [&[u8]; 12] = [
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/block_with_hole.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/conics.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/sphere_poles.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/cone_vertex_loop.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/spline_seam.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/swept_lines.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/offsets.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/void.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/hand/faceted.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/occt/torus_part.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/occt/revolve_part.stp"),
    include_bytes!("../../../../fixtures/io/cad/step/brep/occt/ellipse_prism.stp"),
];

fn budget() -> Option<Budget> {
    let limits = LimitRequest::default().bytes(1 << 20).elements(1 << 18).alloc(256 << 20).wall_ms(2_000);
    Budget::new(Principal::Script, &limits).ok()
}

fn build(file: &P21File) {
    let Ok(header) = resolve_header(file, &HeaderOptions::default()) else { return };
    let Some(mut budget) = budget() else { return };
    let id = |n: u64| [n as u8; 16];
    if let Ok(built) = build_bodies(file, &header, &BrepOptions::default(), &id, &mut budget, &|| false) {
        for b in &built.bodies {
            let bytes = fid_geo_cad::encode(&b.body);
            assert_eq!(fid_geo_cad::decode(&bytes).as_ref(), Ok(&b.body));
        }
    }
}

/// Four bytes: entity, parameter, what to do, with what.
fn change(file: &mut P21File, [e, p, how, with]: [u8; 4]) {
    let numbers: Vec<u64> = file.data.keys().copied().collect();
    let pick = |k: u8, more: u8| numbers.get((usize::from(k) * 256 + usize::from(more)) % numbers.len().max(1)).copied();
    let Some(n) = pick(e, p) else { return };
    let other = pick(with, how).unwrap_or(n);
    if how == 255 {
        file.data.remove(&n);
        return;
    }
    let Some(inst) = file.data.get_mut(&n) else { return };
    let part = usize::from(p >> 5) % inst.parts.len().max(1);
    let Some((_, params)) = inst.parts.get_mut(part) else { return };
    let mut at = params;
    // Into a list, if there is one.
    let count = at.len().max(1);
    let i = usize::from(p) % count;
    if let Some(Param::List(_)) = at.get(i) {
        let Some(Param::List(l)) = at.get_mut(i) else { return };
        at = l;
    }
    let count = at.len().max(1);
    let i = usize::from(with) % count;
    match how % 12 {
        0 => {
            if let Some(x) = at.get_mut(i) {
                *x = Param::Ref(other);
            }
        }
        1 => {
            if i < at.len() {
                at.remove(i);
            }
        }
        2 => {
            if let Some(x) = at.get(i).cloned() {
                at.push(x);
            }
        }
        3 => at.reverse(),
        4..=9 => {
            const VALUES: [f64; 12] =
                [0.0, -1.0, 1e-9, 1e-7, 1e300, -1e300, 5e-324, 0.5, 3.0, 1e6, 6.283185307179586, -0.0];
            if let Some(x) = at.get_mut(i) {
                if let Param::Real(v, _) = x {
                    let k = VALUES.get(usize::from(with) % VALUES.len()).copied().unwrap_or(0.0);
                    let new = if how % 2 == 0 { k } else { *v + k };
                    *x = Param::Real(new, None);
                } else if let Param::Enum(_) = x {
                    if let Some(t) = fid_io_step::Ident::new(if with % 2 == 0 { "T" } else { "F" }) {
                        *x = Param::Enum(t);
                    }
                } else if let Param::Int(v) = x {
                    *v = i64::from(with) - 8;
                }
            }
        }
        10 => {
            if let Some(x) = at.get_mut(i) {
                *x = Param::Unset;
            }
        }
        _ => {
            if let Some(x) = at.get_mut(i) {
                *x = Param::List(vec![x.clone(), Param::Ref(other)]);
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else { return };
    let Some(mut limits) = budget() else { return };
    if first % 2 == 0 {
        if let Ok(file) = parse_with(rest, &mut limits, &ParseOptions::default()) {
            build(&file);
        }
        return;
    }
    let part = PARTS[usize::from(first / 2) % PARTS.len()];
    let Ok(mut file) = parse_with(part, &mut limits, &ParseOptions::default()) else { return };
    for c in rest.chunks_exact(4).take(6) {
        change(&mut file, [c[0], c[1], c[2], c[3]]);
    }
    build(&file);
});
