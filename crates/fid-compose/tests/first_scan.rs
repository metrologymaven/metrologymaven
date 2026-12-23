//! The first scan of a new user, from the files to the label on the worst place, with nothing but the
//! `fid` program. Run it on every new base; `docs/cli/first-project.md` describes the same steps.
//!
//! The part is a box of 60 x 40 x 20 mm with a bump of 0.3 mm, scanned turned and moved, with a scatter of
//! 5 um. Places of the nominal are compared with their limits, and a report has them; nothing is decided
//! yet, and no uncertainty is evaluated.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use computer::*;
use fid_canon::CValue as V;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use std::collections::BTreeMap;
use std::sync::Arc;

type V3 = [f64; 3];
const SIZE: V3 = [0.06, 0.04, 0.02];
/// Where the bump is on the top of the nominal, its height and its radius.
const BUMP: ([f64; 2], f64, f64) = ([0.04, 0.025], 0.0003, 0.005);
const SCATTER: f64 = 5e-6;

/// The box with the edges of its cells about `cell` long; `put` moves its points.
fn boxed(cell: f64, put: impl Fn(V3) -> V3) -> Vec<u8> {
    let n = SIZE.map(|s| (s / cell).round().max(1.) as u64);
    let (mut ids, mut points, mut triangles) = (BTreeMap::new(), Vec::new(), Vec::new());
    for (a, b, c) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
        for (i, j, top) in (0..n[a]).flat_map(|i| (0..n[b]).flat_map(move |j| [(i, j, false), (i, j, true)])) {
            let corner = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|(i, j)| {
                let mut at = [0; 3];
                (at[a], at[b], at[c]) = (i, j, if top { n[c] } else { 0 });
                *ids.entry(at).or_insert_with(|| {
                    points.push(put(std::array::from_fn(|k| SIZE[k] * at[k] as f64 / n[k] as f64)));
                    points.len() as u64 - 1
                })
            });
            let [p, q, r, s] = corner;
            triangles.extend(if top { [[p, q, r], [p, r, s]] } else { [[p, r, q], [p, s, r]] });
        }
    }
    let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &triangles).unwrap();
    let counts = MeshImportCounts {
        vertices: mesh.vertex_count(),
        faces: mesh.triangle_count(),
        degenerate_faces: 0,
        non_manifold_edges: 0,
        unreferenced_vertices: 0,
    };
    let geometry = BuiltMesh { mesh, source_precision: SourcePrecision::F64, counts, custom_attrs: BTreeMap::new() };
    tmf::write(
        &[tmf::Item { object: 1, name: "".into(), geometry: Arc::new(geometry), frames: vec![tmf::IDENTITY] }],
        None,
    )
    .unwrap()
}

/// Where the scanner saw a place of the part.
fn seen([x, y, z]: V3) -> V3 {
    let ((sa, ca), (sb, cb)) = (4f64.to_radians().sin_cos(), (-3f64).to_radians().sin_cos());
    let (x, y) = (x * ca - y * sa, x * sa + y * ca);
    let (y, z) = (y * cb - z * sb, y * sb + z * cb);
    [x + 0.0015, y - 0.0008, z + 0.0006]
}

/// The place with its bump and its scatter, a fixed one of -1 to 1 for each place.
fn measured(p: V3) -> V3 {
    let key = p.iter().fold(7u64, |k, x| k.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (x * 1e7).round() as u64);
    let part = |k: u64| (key.wrapping_mul(0xd134_2543_de82_ef95 + 2 * k) >> 40) as f64 / (1u64 << 23) as f64 - 1.;
    let mut q: V3 = std::array::from_fn(|k| p[k] + SCATTER * part(k as u64));
    let ([x, y], high, radius) = BUMP;
    let far = (p[0] - x).hypot(p[1] - y) / radius;
    if p[2] == SIZE[2] && far < 1. {
        q[2] += high * (far * std::f64::consts::FRAC_PI_2).cos().powi(2);
    }
    seen(q)
}

fn number(v: &V, key: &str) -> f64 {
    let V::Obj(o) = v else { panic!("{v:?}") };
    let Some(V::Num(x)) = o.get(key) else { panic!("{key}: {v:?}") };
    *x
}
fn inner<'a>(v: &'a V, key: &str) -> &'a V {
    let V::Obj(o) = v else { panic!("{v:?}") };
    &o[key]
}

#[test]
fn a_first_scan_with_only_the_program() {
    let pc = Computer::new("first-scan");
    let (work, scans) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("scans", "import", &scans)]);
    std::fs::write(scans.join("nominal.3mf"), boxed(1., |p| p)).unwrap();
    std::fs::write(scans.join("scan.3mf"), boxed(0.0005, measured)).unwrap();

    pc.done(None, &["project", "create-project", "--target", "root:work/first", "--label", "First"]);
    let project = Some("root:work/first");
    let run = |args: &[&str]| pc.done(project, args).1;
    // An import does not say what it made: the new one in the list is it.
    let mut known: Vec<String> = Vec::new();
    let mut import = |file: &str| {
        run(&["import", "mesh-3mf", "--source", file]);
        let list = run(&["project", "list-elements"]);
        let all: Vec<String> = items(&list, "elements").iter().map(|e| text(e, "id")).collect();
        let new: Vec<String> = all.iter().filter(|id| !known.contains(id)).cloned().collect();
        known = all;
        assert_eq!(new.len(), 1);
        new[0].clone()
    };
    let nominal = import("root:scans/nominal.3mf");
    let scan = import("root:scans/scan.3mf");

    // A box fits in more than one way, and the program asks which one is meant.
    let pair = ["--measured", scan.as_str(), "--reference", nominal.as_str()];
    let near = run(&[&["align", "run-prealign"], &pair[..]].concat());
    assert!(items(&near, "candidates").len() > 1);
    let compare = ["compare", "surface-cad", "--actual", scan.as_str(), "--nominal", nominal.as_str()];
    let how = ["--max-distance", "2mm", "--max-angle", "45deg", "--method", "normal"];
    let compare = [&compare[..], &how[..]].concat();
    let start = text(&near, "alignment");
    run(&["align", "set-active", "--alignment", &start]);
    let (_, why) = pc.refused(project, &compare);
    assert!(why.contains("ambiguous"), "{why}");
    // The scan lies nearly where the nominal does, so the right one moves it least, as the page says.
    let moved = |c: &V| {
        let shift = items(inner(c, "transform"), "t").iter().map(|x| if let V::Num(x) = x { x * x } else { panic!() });
        shift.sum::<f64>().sqrt()
    };
    let good = items(&near, "candidates").iter().filter(|c| number(c, "score") > 0.9);
    let least = good.min_by(|a, b| moved(a).total_cmp(&moved(b))).unwrap();
    assert!(moved(least) < 0.01, "{near:?}");
    let rank = number(least, "rank").to_string();
    let near = run(&[&["align", "run-prealign"], &pair[..], &["--candidate-index", &rank]].concat());
    let start = text(&near, "alignment");
    let fit = ["--parent", start.as_str(), "--metric", "point_to_plane"];
    let fit = run(&[&["align", "run-bestfit"], &pair[..], &fit[..]].concat());
    run(&["align", "set-active", "--alignment", &text(&fit, "alignment")]);

    // The refusal of a wrong word says which words there are.
    let mut wrong = compare.clone();
    *wrong.last_mut().unwrap() = "nomal";
    let (_, why) = pc.refused(project, &wrong);
    assert!(why.contains(r#""normal", "shortest"; did you mean "normal"?"#), "{why}");

    let compared = run(&compare);
    let report = inner(&compared, "report");
    let (high, loose) = (BUMP.1, 4. * SCATTER);
    assert!((number(report, "max") - high).abs() < loose, "{report:?}");
    assert!(number(report, "min") > -loose && number(report, "mean").abs() < loose, "{report:?}");
    assert_eq!(number(report, "no_match"), 0.);
    let field = text(&items(&compared, "outputs")[0], "element");

    let bands = ["--field", field.as_str(), "--bands", "-0.1mm,0.1mm"];
    let bands = run(&[&["compare", "surface-bin"], &bands[..]].concat());
    let counts: Vec<f64> = items(&bands, "summary").iter().map(|b| number(b, "count")).collect();
    assert!(counts.len() == 3 && counts[0] == 0. && counts[2] > 10. && counts[1] > 50. * counts[2], "{counts:?}");

    let worst = ["--field", field.as_str(), "--count", "1", "--separation", "5mm"];
    let worst = run(&[&["compare", "extreme-search"], &worst[..]].concat());
    let found = text(&items(&worst, "outputs")[0], "element");
    let labels = run(&["compare", "point-add-labels-extremes", "--extremes", &found]);
    let placed = items(inner(&labels, "report"), "placed");
    assert!((number(&placed[0], "value") - high).abs() < loose);
    let top = seen([BUMP.0[0], BUMP.0[1], SIZE[2] + high]);
    for (at, want) in items(&placed[0], "anchor").iter().zip(top) {
        assert!(matches!(at, V::Num(x) if (x - want).abs() < 2. * loose), "{placed:?} {top:?}");
    }

    // Two places of the nominal, on the flat top and on the bump, with limits. The active alignment places them.
    let point = |name: &str, x: &str, y: &str| {
        let at = ["--position", x, "--position", y, "--position", "20mm"];
        let out = ["--direction", "0", "--direction", "0", "--direction", "1"];
        let limits = ["--search-radius", "6mm", "--lower", "-0.1mm", "--upper", "0.1mm", "--name", name];
        let made = run(&[&["compare", "point-create", "--nominal", &nominal], &at[..], &out, &limits].concat());
        let V::Str(id) = &items(&made, "outputs")[0] else { panic!("{made:?}") };
        id.clone()
    };
    let (flat, bump) = (point("Top", "15mm", "15mm"), point("Bump", "40mm", "25mm"));
    let read = ["compare", "point-evaluate", "--points", &flat, "--points", &bump, "--actual", &scan];
    let read = run(&read);
    for (row, (value, within)) in items(&read, "points").iter().zip([(0., true), (high, false)]) {
        assert!((number(row, "value") - value).abs() < loose, "{row:?}");
        assert_eq!(inner(inner(row, "comparison"), "inside"), &V::Bool(within), "{row:?}");
        assert_eq!(text(row, "decision"), "NOT_DECIDABLE");
        let against: Vec<String> = items(row, "speaks_against").iter().map(|a| text(a, "reason")).collect();
        let want = if within {
            vec!["no_governing_spec", "no_uncertainty"]
        } else {
            vec!["points_outside_limits", "no_governing_spec", "no_uncertainty"]
        };
        assert_eq!(against, want, "{row:?}");
    }
    // The start of the best-fit is only near, and that speaks against a place that was read with it.
    let near = ["compare", "point-evaluate", "--points", &flat, "--actual", &scan, "--alignment", &start];
    let near = run(&near);
    let against = items(&items(&near, "points")[0], "speaks_against");
    assert!(against.iter().any(|a| text(a, "reason") == "pose_in_doubt"), "{near:?}");
    run(&["compare", "point-add-label", "--source", &bump]);

    // The report has the comparison and both places with what is known against them.
    run(&["compare", "point-evaluate", "--points", &flat, "--actual", &scan]);
    let made = run(&["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "First scan"]);
    let report = text(&made, "report_id");
    for (export, file) in [("export-pdf", "first.pdf"), ("export-html", "first.html")] {
        run(&["report", export, "--resolved", &report, "--root", "root:work", "--name", file]);
    }
    assert!(std::fs::read(work.join("first.pdf")).unwrap().starts_with(b"%PDF"));
    let shown = std::fs::read_to_string(work.join("first.html")).unwrap();
    // A number and its unit stay on one line, in a tag of their own.
    let shown = shown.replace("<span class=\"w\">", "").replace("</span>", "");
    for text in [
        "1 of 2 places on a scan is outside its limits: Bump.",
        "Scan comparison 1 of 1",
        "Places on scans",
        "Top at 15.000, 15.000, 20.000 mm",
        "above the upper limit",
        "All ",
        " points in the file that are taken for this face lie within the limits, in this alignment, which was fitted to \
         this same scan.",
        "no standard is named that says how the value has to be measured; no uncertainty was evaluated",
        "A scan samples a surface, so no place is decided.",
    ] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
    assert!(!shown.contains("CONFORM") && !shown.contains("missed"), "{shown}");
    // Nothing is said about a size, and every result of a scan command is in the list of elements.
    assert!(!String::from_utf8(fid_canon::to_canonical_bytes(&read).unwrap()).unwrap().contains("could_miss"));
    let list = run(&["project", "list-elements", "--check-scan-results", "true"]);
    assert_eq!(number(inner(&list, "scan_results"), "cannot_be_read"), 0.);
    assert!(items(inner(&list, "scan_results"), "results").len() > 4);
    run(&["journal", "verify-chain"]);
}
