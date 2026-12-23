//! Acceptance tests of SCAN.MESHOP.SEL through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use synth::*;

const FLAT: usize = 162;
const ARC: usize = 10;
const CORE: f64 = 0.045;
const FILLET: f64 = 0.005;

/// A 100 mm cube about the origin with 5 mm fillets. Every face carries the same lines: the flat part
/// in equal steps, then each half fillet in equal angles. A point of the sharp cube beyond the flat
/// part goes to the sphere or cylinder around the nearest point of the inner cube.
fn filleted_cube() -> Mesh {
    let arc =
        |i: usize| if i == ARC { FILLET } else { FILLET * (i as f64 / ARC as f64 * std::f64::consts::FRAC_PI_4).tan() };
    let mut lines: Vec<f64> = (1..=ARC).rev().map(|i| -CORE - arc(i)).collect();
    lines.extend((0..=FLAT).map(|i| CORE * (2. * i as f64 / FLAT as f64 - 1.)));
    lines.extend((1..=ARC).map(|i| CORE + arc(i)));
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut triangles = Vec::new();
    let mut known = BTreeMap::new();
    for axis in 0..3 {
        for side in [-1., 1.] {
            let mut ids = Vec::new();
            for &b in &lines {
                for &a in &lines {
                    let mut p = [0.; 3];
                    p[axis] = side * (CORE + FILLET);
                    p[(axis + 1) % 3] = a;
                    p[(axis + 2) % 3] = b;
                    let core = p.map(|v: f64| v.clamp(-CORE, CORE));
                    let d = [p[0] - core[0], p[1] - core[1], p[2] - core[2]];
                    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    let q: [f64; 3] = std::array::from_fn(|k| core[k] + FILLET * d[k] / l);
                    // Two faces share the 45 degree line of a fillet.
                    let key = q.map(|v| (v * 1e11).round() as i64);
                    ids.push(*known.entry(key).or_insert_with(|| {
                        points.push(q);
                        points.len() as u64 - 1
                    }));
                }
            }
            let n = lines.len();
            for j in 0..n - 1 {
                for i in 0..n - 1 {
                    let c = [ids[j * n + i], ids[j * n + i + 1], ids[(j + 1) * n + i + 1], ids[(j + 1) * n + i]];
                    if side > 0. {
                        triangles.extend([[c[0], c[1], c[2]], [c[0], c[2], c[3]]]);
                    } else {
                        triangles.extend([[c[0], c[2], c[1]], [c[0], c[3], c[2]]]);
                    }
                }
            }
        }
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}
fn centroids(m: &Mesh) -> Vec<[f64; 3]> {
    m.triangles()
        .map(|t| std::array::from_fn(|k| t.iter().map(|&v| m.vertex(v).unwrap()[k]).sum::<f64>() / 3.))
        .collect()
}
fn region(p: &Project, id: Uuid) -> &[bool] {
    let Element::Region(r) = &p.elements[&id] else { panic!() };
    &r.triangles
}

#[test]
fn patches_and_curvature_find_the_faces_and_fillets_of_a_cube() {
    let cube = filleted_cube();
    let at = centroids(&cube);
    let beyond = |c: &[f64; 3]| c.iter().filter(|v| v.abs() > CORE).count();
    let start = || {
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(cube.clone()));
        p
    };
    let mut p = start();
    assert_eq!(cube.triangle_count(), 12 * 182 * 182);
    let before = p.elements[&id(1)].digest();
    let seed = at.iter().position(|c| c[2] > 0.0499 && c[0].abs() < 0.001 && c[1].abs() < 0.001).unwrap();
    // The first facet of a fillet turns by half of 45/10 degrees, 0.039 rad, which is above 0.035.
    let line = format!("mesh select-patch --mesh {} --seed {seed} --angle 0.035 --json", id(1));
    let (top, report) = cli(&mut p, &line).unwrap();
    let want: Vec<bool> = at.iter().map(|c| c[2] > 0.04999 && beyond(c) == 1).collect();
    assert_eq!(region(&p, top[0]), want);
    let count = want.iter().filter(|w| **w).count();
    assert_eq!((count, num(field(&report, "triangles")) as usize), (2 * FLAT * FLAT, count));
    // Only the vertices inside the patch belong to it alone.
    assert_eq!(num(field(&report, "vertices")) as usize, (FLAT - 1) * (FLAT - 1));
    // Half a turn reaches everything.
    let line = format!("mesh select-patch --mesh {} --seed {seed} --angle 90deg", id(1));
    let (_, all) = cli(&mut p, &line).unwrap();
    assert_eq!(num(field(&all, "triangles")) as usize, at.len());

    let line = format!("mesh select-curvature --mesh {} --min 80 --max 120", id(1));
    let bent = cli(&mut p, &line).unwrap().0[0];
    let mut agree = 0;
    for (chosen, c) in region(&p, bent).iter().zip(&at) {
        agree += usize::from(*chosen == (beyond(c) == 2));
        assert!(!chosen || beyond(c) > 1, "flat triangle at {c:?}");
    }
    // The triangles at the lines where the curvature steps from 0 to 100 and on to 200 lie between.
    let share = agree as f64 / at.len() as f64;
    assert!(share >= 0.98, "{share}");

    let kept = cli(&mut p, &format!("mesh isolate-selection --mesh {} --selection {}", id(1), top[0])).unwrap().0[0];
    let rest = cli(&mut p, &format!("mesh delete-selection --mesh {} --selection {}", id(1), top[0])).unwrap().0[0];
    let [kept_mesh, rest_mesh] = [kept, rest].map(|k| p.mesh(k).unwrap().mesh().clone());
    assert_eq!(kept_mesh.triangle_count() as usize, count);
    assert_eq!(kept_mesh.triangle_count() + rest_mesh.triangle_count(), cube.triangle_count());
    assert!((area(&kept_mesh) - 4. * CORE * CORE).abs() < 1e-12);
    assert_eq!(p.elements[&id(1)].digest(), before);
    // The selection is of the whole mesh, not of what was left of it.
    let n = p.journal.len();
    let line = format!("mesh delete-selection --mesh {rest} --selection {}", top[0]);
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "geo.selection.stale");
    assert_eq!(p.journal.len(), n);
    replays(&p, start());
}

/// Two spheres about the origin, the inner one with 60 % of the radius.
fn shells() -> (Mesh, u64) {
    let (a, b) = (icosphere(0.05, 3), icosphere(0.03, 3));
    let mut points: Vec<[f64; 3]> = (0..a.vertex_count()).map(|i| a.vertex(i).unwrap()).collect();
    points.extend((0..b.vertex_count()).map(|i| b.vertex(i).unwrap()));
    let mut t: Vec<[u64; 3]> = a.triangles().collect();
    t.extend(b.triangles().map(|t| t.map(|v| v + a.vertex_count())));
    (Mesh::from_points(FRAME, &points, &t).unwrap(), a.triangle_count())
}

#[test]
fn a_camera_sees_only_the_near_side_of_the_outer_shell() {
    let (m, outer) = shells();
    let at = centroids(&m);
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(m));
    // A lasso along z that covers both shells.
    let lasso: Vec<bool> = at.iter().map(|c| c[0].hypot(c[1]) < 0.02).collect();
    select(&mut p, 7, id(1), lasso.clone());
    let fresh = p.clone();
    for view in ["perspective --eye 0,0,1", "orthographic --direction 0,0,-3"] {
        let line = format!("mesh select-visible --mesh {} --selection {} --projection {view}", id(1), id(7));
        let seen = cli(&mut p, &line).unwrap().0[0];
        for (i, chosen) in region(&p, seen).iter().enumerate() {
            assert_eq!(*chosen, lasso[i] && (i as u64) < outer && at[i][2] > 0., "{view} {:?}", at[i]);
        }
    }
    replays(&p, fresh);
    let line = format!("mesh select-visible --mesh {} --selection {} --projection perspective", id(1), id(7));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.mesh.invalid_parameter");
    p.selections.get_mut(&id(7)).unwrap().digest = fid_types::Digest::TOMBSTONE;
    let line = format!("mesh delete-selection --mesh {} --selection {}", id(1), id(7));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "geo.selection.stale");
}

#[test]
fn triangles_near_a_mesh_or_cad_reference_drive_a_thickness_map() {
    let mut p = Project::default();
    let (plate, _) = step_plate(59, STEPS, |_, _| false);
    let at = centroids(&plate);
    p.elements.insert(id(1), mesh(plate));
    p.elements.insert(id(2), Element::Cad { body: Box::new(step_plate_body()), frame: FRAME });
    let faces = step_plate_body().faces().len();
    // Face 4 is the top of the 3 mm region.
    select(&mut p, 5, id(2), (0..faces).map(|f| f == 4).collect());
    let sheet = Mesh::from_points(
        FRAME,
        &[[WIDTH, 0., 0.003], [2. * WIDTH, 0., 0.003], [2. * WIDTH, DEPTH, 0.003], [WIDTH, DEPTH, 0.003]],
        &[[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    p.elements.insert(id(3), mesh(sheet));
    let want: Vec<bool> = at.iter().map(|c| (c[2] - 0.003).abs() < 1e-9 && c[0] > WIDTH && c[0] < 2. * WIDTH).collect();
    assert!(want.contains(&true));
    let mut made = Vec::new();
    for reference in [format!("{} --faces {}", id(2), id(5)), id(3).to_string()] {
        let line = format!("mesh select-on-surface --mesh {} --distance 0.01mm --reference {reference}", id(1));
        made.push(cli(&mut p, &line).unwrap().0[0]);
        assert_eq!(region(&p, made[made.len() - 1]), want);
    }
    // The selection restricts a wall-thickness map to its inner vertices.
    let line = format!("compare thickness-wall --source {} --max-thickness 0.01 --selection {}", id(1), made[0]);
    let (_, report) = cli(&mut p, &line).unwrap();
    assert_eq!(num(field(&report, "valid")), 19. * 29.);
    for k in ["min", "max", "mean"] {
        assert!((num(field(&report, k)) - 0.003).abs() < 1e-12);
    }
}

/// The top of the 3 mm region of a plate turned in space, by its CAD face.
#[test]
fn a_turned_cad_face_selects_the_same_triangles() {
    let (plate, _) = step_plate(59, STEPS, |_, _| false);
    let at = centroids(&plate);
    let points: Vec<[f64; 3]> = (0..plate.vertex_count()).map(|i| turned(plate.vertex(i).unwrap())).collect();
    let moved = Mesh::from_points(FRAME, &points, &plate.triangles().collect::<Vec<_>>()).unwrap();
    let body = step_plate_body_at(turned);
    let faces = body.faces().len();
    let mut start = Project::default();
    start.elements.insert(id(1), mesh(moved));
    start.elements.insert(id(2), Element::Cad { body: Box::new(body), frame: FRAME });
    for (k, height) in STEPS.into_iter().enumerate() {
        let mut p = start.clone();
        select(&mut p, 5, id(2), (0..faces).map(|f| f == 3 + k).collect());
        let line = format!(
            "mesh select-on-surface --mesh {} --distance 0.01mm --reference {} --faces {}",
            id(1),
            id(2),
            id(5)
        );
        let made = cli(&mut p, &line).unwrap().0[0];
        let want: Vec<bool> = at.iter().map(|c| (c[2] - height).abs() < 1e-9 && synth::region(c[0]) == k).collect();
        assert_eq!(region(&p, made), want, "face {}", 3 + k);
    }
}

/// A name that nothing has is not a selection whose element changed.
#[test]
fn an_unknown_selection_is_not_a_stale_one() {
    let mut p = Project::default();
    let (part, _) = step_plate(3, STEPS, |_, _| false);
    p.elements.insert(id(1), mesh(part));
    let line = format!("mesh smooth --mesh {} --selection {} --max-displacement 1e-4", id(1), id(7));
    let e = cli(&mut p, &line).unwrap_err();
    assert_eq!((e.code, e.detail.contains(&id(7).to_string())), ("geo.selection.not_found", true));
}
