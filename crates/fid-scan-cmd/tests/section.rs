//! Acceptance tests of SCAN.SECT.SLICE, SCAN.SECT.CUT and SCAN.SECT.WHISK through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_ooc::{to_chunks, ChunkCache, LayoutParams, MemStore};
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_cmd::{Element, Project};
use fid_scan_sect::cut::Actual;
use std::f64::consts::{PI, TAU};
use synth::*;

const ROUND: usize = 1000;

fn cylinder(scale: [f64; 3]) -> Mesh {
    tube(ROUND, 100, 0.1, 43, scale, |_| Some(0.02))
}
/// Radius 0.1 mm larger on the half with angle below pi.
fn offset(gap: Option<(f64, f64)>) -> Mesh {
    tube(ROUND, 100, 0.1, 43, [1.; 3], move |a| match gap {
        Some((from, to)) if a >= from && a < to => None,
        _ => Some(if a < PI { 0.0201 } else { 0.02 }),
    })
}
fn sections() -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(cylinder([1.; 3])));
    p.elements.insert(id(2), mesh(offset(None)));
    // 10 mm of arc is 0.5 rad on the 20 mm radius.
    p.elements.insert(id(3), mesh(offset(Some((4.0, 4.5)))));
    p
}
const DEF: &str = "parallel:z0=0.01,step=0.02,count=4";

#[test]
fn a_cylinder_mesh_gives_one_closed_curve_per_plane() {
    let mut p = sections();
    let before = p.elements[&id(1)].digest();
    let (made, report) =
        cli(&mut p, &format!("compare section-create --def {DEF} --actual {} --nominal {} --json", id(1), id(1)))
            .unwrap();
    assert_eq!(p.elements[&id(1)].digest(), before);
    let Element::Section(s) = &p.elements[&made[0]] else { panic!() };
    assert_eq!(s.element.planes.len(), 4);
    let chordal = 0.02 * (1. - (PI / ROUND as f64).cos());
    for (k, plane) in s.element.planes.iter().enumerate() {
        let z = 0.01 + 0.02 * k as f64;
        let Some(Actual::Curves(curves)) = &plane.actual else { panic!() };
        assert_eq!(curves.len(), 1);
        assert!(curves[0].closed);
        assert_eq!(curves[0].normals.len(), curves[0].points.len());
        // Two triangles per facet, so at least two crossings each.
        assert!(curves[0].points.len() >= 2 * ROUND);
        for (q, n) in curves[0].points.iter().zip(&curves[0].normals) {
            assert!((q[2] - z).abs() <= 1e-12);
            let r = q[0].hypot(q[1]);
            assert!(r <= 0.02 + 1e-15 && r >= 0.02 - chordal - 1e-15, "{r}");
            assert!((n[0] * q[0] + n[1] * q[1]) / r > 0.999, "outward");
        }
        assert_eq!(plane.nominal.as_ref().unwrap().curves, *curves);
    }
    let rows = list(field(&report, "planes"));
    let length = num(field(&list(field(&rows[0], "actual_curves"))[0], "length_m"));
    assert!((length - 0.04 * PI).abs() < 1e-6);
    replays(&p, sections());
}

#[test]
fn cloud_sections_count_the_slab_points_and_frames_must_agree() {
    let mut rng = Rng(5);
    let points: Vec<[f64; 3]> = (0..20_000).map(|_| [rng.uniform(), rng.uniform(), 0.1 * rng.uniform()]).collect();
    let mut p = sections();
    p.elements.insert(id(9), cloud(&points));
    let other = FrameRef::from_bytes([2; 16]);
    let far = Mesh::from_points(other, &[[0.; 3], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2]]).unwrap();
    p.elements.insert(id(8), mesh(far));
    let line = format!("compare section-create --def {DEF} --actual {}", id(9));
    let (made, report) = cli(&mut p, &format!("{line} --slab-thickness 0.2mm")).unwrap();
    for (k, row) in list(field(&report, "planes")).iter().enumerate() {
        let z = 0.01 + k as f64 * 0.02;
        let want = points.iter().filter(|q| (q[2] - z).abs() <= 1e-4).count();
        assert!(want > 20);
        assert_eq!(num(field(row, "actual_points")), want as f64);
    }
    assert!(matches!(&p.elements[&made[0]], Element::Section(s) if s.element.slab_thickness == Some(0.0002)));
    let journal = p.journal.len();
    let fail = |p: &mut Project, line: String| cli(p, &line).unwrap_err().code;
    assert_eq!(fail(&mut p, format!("{line} --slab-thickness 0.2mm --nominal {}", id(8))), "geo.frame.mismatch");
    assert_eq!(fail(&mut p, line.clone()), "scan.sect.bad_thickness");
    assert_eq!(fail(&mut p, format!("compare section-create --def {DEF}")), "scan.sect.no_source");
    for def in ["parallel:z0=0,step=0,count=4", "single:q=1", "single:z=0,z=0", "round:z=0", "single:z=0,frame=x"] {
        let line = format!("compare section-create --def {def} --actual {}", id(1));
        assert_eq!(fail(&mut p, line), "scan.sect.bad_definition", "{def}");
    }
    let frame = "single:z=0.05,frame=02020202-0202-0202-0202-020202020202";
    let line = format!("compare section-create --def {frame} --actual {}", id(1));
    assert_eq!(fail(&mut p, line), "geo.frame.mismatch");
    assert_eq!(p.journal.len(), journal);
}

#[test]
fn whiskers_on_a_half_offset_cylinder() {
    let mut p = sections();
    let create = format!("compare section-create --def {DEF} --actual {} --nominal {}", id(2), id(1));
    let section = cli(&mut p, &create).unwrap().0[0];
    for spacing in ["0.001", "0.0005"] {
        let d: f64 = spacing.parse().unwrap();
        let line = format!("compare section-compare --section {section} --spacing {spacing} --max-distance 0.002");
        let (made, report) = cli(&mut p, &line).unwrap();
        let Element::SectionComparison { comparison, .. } = &p.elements[&made[0]] else { panic!() };
        let nominal: f64 = 2. * ROUND as f64 * 0.02 * (PI / ROUND as f64).sin();
        for (plane, row) in comparison.planes.iter().zip(list(field(&report, "planes"))) {
            assert_eq!(plane.stations.len(), (nominal / d).ceil() as usize);
            assert!((num(field(row, "max")) - 1e-4).abs() < 1e-6);
            assert!(num(field(row, "min")).abs() < 1e-6);
            let mut enlarged = 0;
            for s in &plane.stations {
                let a = s.position[1].atan2(s.position[0]).rem_euclid(TAU);
                // The step between the halves is one facet wide.
                if [0., PI, TAU].iter().any(|e| (a - e).abs() < 0.02) {
                    continue;
                }
                let want = if a < PI { 1e-4 } else { 0. };
                enlarged += usize::from(a < PI);
                assert!((s.value.unwrap() - want).abs() <= 1e-6, "{a} {:?}", s.value);
            }
            assert!(enlarged > plane.stations.len() / 3);
            assert_eq!(plane.stats.valid + plane.stats.no_match, plane.stations.len() as u64);
        }
    }
    replays(&p, sections());
}

#[test]
fn stations_in_a_gap_have_no_value_and_are_counted() {
    let mut p = sections();
    let create = format!("compare section-create --def single:z=0.05 --actual {} --nominal {}", id(3), id(1));
    let section = cli(&mut p, &create).unwrap().0[0];
    let line = format!("compare section-compare --section {section} --spacing 1mm --max-distance 2mm");
    let made = cli(&mut p, &line).unwrap().0[0];
    let Element::SectionComparison { comparison, .. } = &p.elements[&made] else { panic!() };
    let plane = &comparison.planes[0];
    let facet = TAU / ROUND as f64;
    let mut inside = 0;
    for s in &plane.stations {
        let a = s.position[1].atan2(s.position[0]).rem_euclid(TAU);
        if a > 4. + facet && a < 4.5 - facet {
            inside += 1;
            assert_eq!(s.value, None);
        } else if (a < 4. - facet || a > 4.5 + facet) && [0., PI, TAU].iter().all(|e| (a - e).abs() > 0.02) {
            assert!(s.value.is_some());
        }
    }
    assert!(inside >= 9);
    assert!(plane.stats.no_match >= inside);
    let values: Vec<f64> = plane.stations.iter().filter_map(|s| s.value).collect();
    assert_eq!(plane.stats.valid as usize, values.len());
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let rms = (values.iter().map(|v| v * v).sum::<f64>() / values.len() as f64).sqrt();
    assert!((plane.stats.mean.unwrap() - mean).abs() < 1e-15 && (plane.stats.rms.unwrap() - rms).abs() < 1e-15);
    // The mean and RMS would be lower if the gap counted as zero.
    assert!(mean > 1e-4 * 0.5);
}

#[test]
fn a_section_without_both_sides_is_refused() {
    let mut p = sections();
    for (side, code) in [("actual", "scan.sect.missing_nominal"), ("nominal", "scan.sect.missing_actual")] {
        let line = format!("compare section-create --def single:z=0.05 --{side} {}", id(1));
        let section = cli(&mut p, &line).unwrap().0[0];
        let n = p.journal.len();
        let line = format!("compare section-compare --section {section} --spacing 1mm --max-distance 2mm");
        assert_eq!(cli(&mut p, &line).unwrap_err().code, code);
        assert_eq!(p.journal.len(), n);
    }
}

#[test]
fn a_cloud_section_is_compared_through_its_corridor() {
    let mut p = sections();
    let mut rng = Rng(7);
    let turns: Vec<f64> = (0..40_000).map(|_| TAU * rng.uniform()).collect();
    let points: Vec<[f64; 3]> =
        turns.iter().map(|a| [0.02005 * a.cos(), 0.02005 * a.sin(), 0.05 + 2e-4 * (rng.uniform() - 0.5)]).collect();
    let normals: Vec<[f64; 3]> = turns.iter().map(|a| [a.cos(), a.sin(), 0.]).collect();
    p.elements.insert(id(9), oriented(&points, &normals));
    p.elements.insert(id(10), cloud(&points));
    let run = |p: &mut Project, k: u128, more: &str| {
        let create = format!(
            "compare section-create --def single:z=0.05 --actual {} --nominal {} --slab-thickness 0.2mm",
            id(k),
            id(1)
        );
        let section = cli(p, &create).unwrap().0[0];
        cli(p, &format!("compare section-compare --section {section} --spacing 0.1mm --max-distance 2mm {more}"))
    };
    // Without normals the angle cannot be tested, which has to be asked for.
    assert_eq!(run(&mut p, 10, "").unwrap_err().code, "scan.sect.no_normals");
    for report in [run(&mut p, 9, "").unwrap().1, run(&mut p, 10, "--max-angle 180deg").unwrap().1] {
        let row = &list(field(&report, "planes"))[0];
        assert_eq!(num(field(row, "no_match")), 0.);
        for k in ["min", "max", "mean", "rms"] {
            assert!((num(field(row, k)) - 5e-5).abs() < 1e-6, "{k}");
        }
    }
}

/// A 1 mm sheet whose near side was not scanned: its far side is not a deviation of 1 mm.
#[test]
fn the_far_side_of_a_sheet_is_not_taken_for_the_near_one() {
    // The sheet as built and turned about two axes, so that nothing is along a coordinate axis.
    fn turned(q: [f64; 3]) -> [f64; 3] {
        let (s, c) = (40. / 41., 9. / 41.);
        let a = [c * q[0] - s * q[1], s * q[0] + c * q[1], q[2]];
        [a[0], 0.6 * a[1] - 0.8 * a[2], 0.8 * a[1] + 0.6 * a[2]]
    }
    let place: [fn([f64; 3]) -> [f64; 3]; 2] = [|q| q, turned];
    for put in &place[..] {
        // The nominal sheet: 40 by 20 mm, from z = 0 to 1 mm.
        let corners: Vec<[f64; 3]> = (0..8)
            .map(|i| put([0.04 * f64::from(i & 1), 0.02 * f64::from(i >> 1 & 1), 0.001 * f64::from(i >> 2 & 1)]))
            .collect();
        let quads: [[u64; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let t: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        let nominal = fid_geo_types::Mesh::from_points(FRAME, &corners, &t).unwrap();
        // Scanned: the top only for x below 20 mm, the bottom everywhere.
        let (mut points, mut normals) = (Vec::new(), Vec::new());
        for i in 0..=400 {
            for j in -2..=2 {
                let (x, y) = (1e-4 * f64::from(i), 0.01 + 5e-5 * f64::from(j));
                if x <= 0.02 {
                    points.push(put([x, y, 0.001]));
                    normals.push(put([0., 0., 1.]));
                }
                points.push(put([x, y, 0.]));
                normals.push(put([0., 0., -1.]));
            }
        }
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(nominal));
        p.elements.insert(id(2), oriented(&points, &normals));
        let (at, n) = (put([0., 0.01, 0.]), put([0., 1., 0.]));
        let words = |v: [f64; 3]| v.map(|x| x.to_string()).join("/");
        let def = format!("single:point={},normal={}", words(at), words(n));
        let (actual, nominal) = (id(2).to_string(), id(1).to_string());
        let flags = ["--def", &def, "--actual", &actual, "--nominal", &nominal, "--slab-thickness", "0.3mm"];
        let out = p.invoke_cli("compare", "section-create", &flags).unwrap();
        let section = string(field(&list(field(&out, "outputs"))[0], "element")).to_string();
        let line = format!("compare section-compare --section {section} --spacing 0.5mm --max-distance 2mm");
        let made = cli(&mut p, &line).unwrap().0[0];
        let Element::SectionComparison { comparison, .. } = &p.elements[&made] else { panic!() };
        let up = put([0., 0., 1.]);
        let (mut near, mut missing) = (0, 0);
        for st in &comparison.planes[0].stations {
            let along = |v: [f64; 3], w: [f64; 3]| v[0] * w[0] + v[1] * w[1] + v[2] * w[2];
            if along(st.normal, up) < 0.9 {
                continue;
            }
            let x = along(st.position, put([1., 0., 0.]));
            if x < 0.0199 {
                near += 1;
                assert!(st.value.unwrap().abs() < 1e-12, "{st:?}");
            } else if x > 0.0205 {
                missing += 1;
                assert_eq!(st.value, None, "{st:?}");
            }
        }
        assert!(near > 30 && missing > 30, "{near} {missing}");
    }
}

/// An actual section tilted by 40 degrees is no counterpart of a flat one at the default cutoff.
#[test]
fn a_surface_beyond_the_angle_cutoff_has_no_whisker() {
    let sheet = |slope: f64| {
        let p: Vec<[f64; 3]> = (0..4)
            .map(|i| (0.02 * f64::from(i & 1) - 0.01, 0.02 * f64::from(i >> 1)))
            .map(|(x, y)| [x, y, slope * x])
            .collect();
        mesh(fid_geo_types::Mesh::from_points(FRAME, &p, &[[0, 1, 3], [0, 3, 2]]).unwrap())
    };
    let mut p = Project::default();
    p.elements.insert(id(1), sheet(0.));
    p.elements.insert(id(2), sheet(40f64.to_radians().tan()));
    let create = format!("compare section-create --def single:y=0.01 --actual {} --nominal {}", id(2), id(1));
    let section = cli(&mut p, &create).unwrap().0[0];
    for (angle, valid) in [("", 0.), ("--max-angle 39deg", 0.), ("--max-angle 41deg", 21.)] {
        let line = format!("compare section-compare --section {section} --spacing 1mm --max-distance 20mm {angle}");
        let report = cli(&mut p, &line).unwrap().1;
        let row = &list(field(&report, "planes"))[0];
        assert_eq!((num(field(row, "valid")), num(field(row, "no_match"))), (valid, 21. - valid), "{angle}");
    }
}

#[test]
fn a_cancelled_section_makes_nothing() {
    let mut p = sections();
    p.cancel = fid_scan_cmd::Cancel::when(|| true);
    let create = format!("compare section-create --def single:z=0.05 --actual {} --nominal {}", id(2), id(1));
    assert_eq!(cli(&mut p, &create).unwrap_err().code, "scan.sect.cancelled");
    assert!(p.journal.is_empty());
    let line = format!("compare thickness-wall --source {} --max-thickness 1mm", id(1));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.thk.cancelled");
}

#[test]
fn replacing_the_mesh_recomputes_the_section_and_its_comparison() {
    let mut p = sections();
    let create = format!("compare section-create --def single:z=0.05 --actual {} --nominal {}", id(2), id(1));
    let section = cli(&mut p, &create).unwrap().0[0];
    let line = format!("compare section-compare --section {section} --spacing 1mm --max-distance 2mm");
    let whiskers = cli(&mut p, &line).unwrap().0[0];
    let old = p.elements[&section].digest();
    let next = mesh(tube(ROUND, 100, 0.1, 43, [1.; 3], |_| Some(0.02003)));
    let digest = next.digest();
    let done = p.replace_input(id(2), next).unwrap();
    assert_eq!(done.iter().map(|d| d.0).collect::<Vec<_>>(), [section, whiskers]);
    let Element::Section(s) = &p.elements[&section] else { panic!() };
    assert_eq!(s.element.sources[0].digest, digest);
    assert_ne!(s.digest(), old);
    let Element::SectionComparison { comparison, .. } = &p.elements[&whiskers] else { panic!() };
    assert_eq!(comparison.section_digest, s.element.digest());
    assert!((comparison.planes[0].stats.mean.unwrap() - 3e-5).abs() < 1e-6);
    assert_eq!(p.journal.len(), 3);
    assert_eq!(p.replace_input(section, p.elements[&section].clone()).unwrap_err().code, "scan.not_replaceable");
}

// ------------------------------------------------------------------ slices

/// 10^6 points on a cylinder of 100 mm diameter with 0.01 mm radial noise, seed 47.
fn noisy(scale: f64) -> Vec<[f64; 3]> {
    let mut rng = Rng(47);
    (0..1_000_000)
        .map(|_| {
            let a = TAU * rng.uniform();
            let r = scale * (0.05 + 1e-5 * rng.normal());
            [r * a.cos(), r * a.sin(), 0.12 * rng.uniform()]
        })
        .collect()
}
const SLICES: &str = "parallel:z0=0.05,step=0.01,count=3";

fn diameter(p: &Project, fit: fid_uuid::Uuid) -> f64 {
    let Element::Record(f) = &p.elements[&fit] else { panic!() };
    2. * num(field(field(f.get("result").unwrap(), "feature"), "r"))
}

fn sliced() -> (Project, Vec<fid_uuid::Uuid>, V, fid_uuid::Uuid, V) {
    let mut p = Project::default();
    p.elements.insert(id(5), cloud(&noisy(1.)));
    let line = format!("compare section-slice-cloud --cloud {} --def {SLICES} --thickness 0.0004 --json", id(5));
    let (slices, report) = cli(&mut p, &line).unwrap();
    let line = format!("compare section-fit-slice --slice {} --fit circle2d-ls", slices[1]);
    let (fits, fitted) = cli(&mut p, &line).unwrap();
    (p, slices, report, fits[0], fitted)
}

#[test]
fn slices_of_a_noisy_cylinder_are_exact_and_fit_a_circle() {
    let points = noisy(1.);
    let (p, slices, report, fit, fitted) = sliced();
    assert_eq!(slices.len(), 3);
    for (k, row) in list(field(&report, "slices")).iter().enumerate() {
        let z = 0.05 + 0.01 * k as f64;
        let want: Vec<u64> =
            (0..points.len()).filter(|&i| (points[i][2] - z).abs() <= 2e-4).map(|i| i as u64).collect();
        assert!(want.len() > 1000);
        assert_eq!(num(field(row, "points")), want.len() as f64);
        let Element::Slice(s) = &p.elements[&slices[k]] else { panic!() };
        assert_eq!(s.slab.indices, want);
        for (i, q) in s.slab.indices.iter().zip(&s.slab.points) {
            // x is the axis least along the normal, here X; y = z x x.
            assert_eq!(*q, [points[*i as usize][0], points[*i as usize][1]]);
        }
    }
    assert_eq!(p.elements[&id(5)].digest(), cloud(&points).digest());
    assert!((diameter(&p, fit) - 0.1).abs() <= 5e-6);
    assert_eq!(string(field(&fitted, "fit")), "fit.ls_circle2@1");
    assert_eq!(string(field(&fitted, "slice")), slices[1].to_string());
    assert!(string(field(&fitted, "algorithm")).starts_with("fit.circle2.ls@"));
    assert_eq!(p.journal.last().unwrap().inputs[0].0, slices[1]);
}

#[test]
fn slices_and_fits_replay_identically() {
    let (p, ..) = sliced();
    let mut fresh = Project::default();
    fresh.elements.insert(id(5), p.elements[&id(5)].clone());
    replays(&p, fresh);
}

#[test]
fn a_chunked_cloud_gives_the_same_slices() {
    let (p, ..) = sliced();
    let mut other = Project::default();
    other.elements.insert(id(5), p.elements[&id(5)].clone());
    let store = MemStore::new();
    let manifest =
        to_chunks(&other.cloud(id(5)).unwrap().data, &store, &LayoutParams { max_chunk_points: 50_000 }).unwrap();
    let raw = fid_canon::to_canonical_bytes(&p.journal[0].params).unwrap();
    other.invoke_chunked("compare_section_slice_cloud", &raw, &manifest, &store, &ChunkCache::new(64 << 20)).unwrap();
    assert_eq!(other.journal[0], p.journal[0]);
}

#[test]
fn a_changed_cloud_recomputes_its_slices_and_then_the_fit() {
    let (mut p, slices, _, fit, _) = sliced();
    let old = p.elements[&slices[1]].digest();
    let done: Vec<_> = p.replace_input(id(5), cloud(&noisy(1.001))).unwrap().iter().map(|d| d.0).collect();
    assert_eq!(done.len(), 4);
    let at = |id| done.iter().position(|d| *d == id).unwrap();
    assert!(at(fit) > at(slices[1]));
    assert_ne!(p.elements[&slices[1]].digest(), old);
    assert!((diameter(&p, fit) - 0.1001).abs() <= 5e-6);
}

#[test]
fn a_slice_with_too_few_points_gives_the_error_of_the_fit() {
    let mut p = Project::default();
    p.elements.insert(id(5), cloud(&[[0.05, 0., 0.05], [0., 0.05, 0.03]]));
    for z in ["0.05", "0.04"] {
        let line = format!("compare section-slice-cloud --cloud {} --def single:z={z} --thickness 1e-9", id(5));
        let slice = cli(&mut p, &line).unwrap().0[0];
        let n = (p.journal.len(), p.elements.len());
        let err = cli(&mut p, &format!("compare section-fit-slice --slice {slice} --fit circle2d-ls")).unwrap_err();
        assert_eq!(err.code, "too_few_points", "{err:?}");
        assert_eq!((p.journal.len(), p.elements.len()), n);
    }
    let line = format!("compare section-slice-cloud --cloud {} --def single:z=0 --thickness 0", id(5));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.sect.bad_thickness");
    assert!(matches!(field(p.journal.last().map(|e| &e.params).unwrap(), "thickness"), V::Num(_)));
}

fn moved(m: &Mesh, put: impl Fn([f64; 3]) -> [f64; 3]) -> Mesh {
    let points: Vec<[f64; 3]> = (0..m.vertex_count()).map(|i| put(m.vertex(i).unwrap())).collect();
    Mesh::from_points(m.frame(), &points, &m.triangles().collect::<Vec<_>>()).unwrap()
}
fn words(v: [f64; 3]) -> String {
    v.map(|x| x.to_string()).join("/")
}

/// The nominal is CAD: exact circles within the tolerance, and whiskers from them to the scan, for the
/// part as drawn and turned.
#[test]
fn a_scan_is_compared_with_the_section_of_its_cad() {
    for put in [|q| q, turned] {
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(moved(&offset(None), put)));
        p.elements.insert(id(2), Element::Cad { body: Box::new(cylinder_body(0.02, 0.1, put)), frame: FRAME });
        let start = p.clone();
        let def = format!(
            "parallel:point={},normal={},step=0.02,count=4",
            words(put([0., 0., 0.01])),
            words(put([0., 0., 1.]))
        );
        let create = format!("compare section-create --def {def} --actual {} --nominal {} --json", id(1), id(2));
        let (made, report) = cli(&mut p, &create).unwrap();
        let rows = list(field(&report, "planes"));
        assert_eq!(rows.len(), 4);
        assert_eq!(string(field(&rows[0], "nominal_algorithm")), "construct.cut_section.cad@1.0.0");
        let Element::Section(s) = &p.elements[&made[0]] else { panic!() };
        for (k, plane) in s.element.planes.iter().enumerate() {
            let curves = &plane.nominal.as_ref().unwrap().curves;
            assert!(curves.len() == 1 && curves[0].closed);
            let (axis, foot) = (put([0., 0., 1.]), put([0., 0., 0.01 + 0.02 * k as f64]));
            for (q, n) in curves[0].points.iter().zip(&curves[0].normals) {
                let d: [f64; 3] = std::array::from_fn(|k| q[k] - foot[k]);
                let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                assert!(dot(d, axis).abs() < 1e-9 && (dot(d, d).sqrt() - 0.02).abs() < 1e-9);
                assert!(dot(*n, d) / 0.02 > 0.999, "outward");
            }
            // The chords stay within the micrometre of the default tolerance.
            let widest = (0..curves[0].points.len())
                .filter_map(|i| curves[0].segment(i))
                .map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt());
            let widest = widest.fold(0., f64::max);
            assert!(0.02 - (0.0004 - widest * widest / 4.).sqrt() <= 1.0001e-6, "{widest}");
        }
        let line = format!("compare section-compare --section {} --spacing 1mm --max-distance 2mm", made[0]);
        let report = cli(&mut p, &line).unwrap().1;
        for row in list(field(&report, "planes")) {
            // One half of the scan is 0.1 mm larger; facets and chords take about a micrometre each.
            assert!((num(field(row, "max")) - 1e-4).abs() < 2.5e-6 && num(field(row, "min")).abs() < 2.5e-6, "{row:?}");
        }
        replays(&p, start);
    }
}

/// A part with steps: the outline has its area, and a plane in a face or a cone is refused with a reason.
#[test]
fn a_stepped_part_gives_its_outline_and_refusals_say_why() {
    for put in [|q| q, turned] {
        let mut p = Project::default();
        p.elements.insert(id(2), Element::Cad { body: Box::new(step_plate_body_at(put)), frame: FRAME });
        let across = |y: f64| format!("single:point={},normal={}", words(put([0., y, 0.])), words(put([0., 1., 0.])));
        let line = format!("compare section-create --def {} --nominal {}", across(0.01), id(2));
        let (made, _) = cli(&mut p, &line).unwrap();
        let Element::Section(s) = &p.elements[&made[0]] else { panic!() };
        let curves = &s.element.planes[0].nominal.as_ref().unwrap().curves;
        assert!(curves.len() == 1 && curves[0].closed);
        // Twice the area is the sum of the cross products about a point of the plane.
        let o = put([0., 0.01, 0.]);
        let mut sum = [0.; 3];
        for (a, b) in (0..curves[0].points.len()).filter_map(|i| curves[0].segment(i)) {
            let (a, b): ([f64; 3], [f64; 3]) =
                (std::array::from_fn(|k| a[k] - o[k]), std::array::from_fn(|k| b[k] - o[k]));
            sum[0] += a[1] * b[2] - a[2] * b[1];
            sum[1] += a[2] * b[0] - a[0] * b[2];
            sum[2] += a[0] * b[1] - a[1] * b[0];
        }
        let area = 0.5 * (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        assert!((area - WIDTH * (STEPS[0] + STEPS[1] + STEPS[2])).abs() < 1e-14, "{area}");
        let line = format!("compare section-create --def {} --nominal {}", across(0.), id(2));
        let e = cli(&mut p, &line).unwrap_err();
        assert!(e.code == "scan.sect.nominal_refused" && e.detail.contains("lies in a face"), "{e:?}");
        let line = format!("compare section-create --def {} --nominal {}", across(0.5), id(2));
        let report = cli(&mut p, &line).unwrap().1;
        assert!(list(field(&list(field(&report, "planes"))[0], "nominal_curves")).is_empty());
    }
}
