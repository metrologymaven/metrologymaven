//! M1: `compare.surface_cad` gives the search radius as `largest_distance` where the distance is not known.
//! Goes to `crates/fid-scan-cmd/tests/`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use fid_canon::CValue;
use fid_geo_frame::Rigid;
use fid_geo_types::{FrameRef, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project, Selection};
use fid_uuid::Uuid;
use solids::{metres, Shape, IDENTITY};

/// A post with the domed end `z = 18 - 0.03 r^2` mm; only the dome is compared.
const POST: Shape = Shape::Dome(11.0, 18.0, 0.03, 16.0);

/// The distance of the point `(0, 0, z)` from the dome in closed form, mm: the least over a fine list of radii.
fn exact(z: f64) -> f64 {
    (0..=1_100_000).map(|i| f64::from(i) * 1e-5).map(|r| r.hypot(18.0 - 0.03 * r * r - z)).fold(f64::MAX, f64::min)
}

/// The report of 60 points, 57 of them 1 mm above the top and three on the axis below, with this search radius.
fn report(max_distance: f64) -> CValue {
    let frame = FrameRef::from_bytes([1; 16]);
    let [actual, nominal, alignment, faces] = [1, 2, 3, 4].map(Uuid::from_u128);
    let body = POST.body(IDENTITY).unwrap().body;
    let mask: Vec<bool> = body.faces().iter().map(|f| f.surface().as_nurbs().is_some()).collect();
    let mut points = vec![metres([0.0, 0.0, 19.0]); 60];
    (points[7], points[30], points[31]) =
        (metres([0.0, 0.0, -1.0]), metres([0.0, 0.0, -1.0]), metres([0.0, 0.0, -1.5]));
    let mut p = Project::default();
    p.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(PointCloud::from_points(frame, &points).unwrap()))));
    p.elements.insert(nominal, Element::Cad { body: Box::new(body), frame });
    p.elements.insert(alignment, Element::Alignment { from: frame, to: frame, pose: Rigid::IDENTITY });
    let digest = p.elements[&nominal].digest();
    p.selections.insert(faces, Selection { target: nominal, digest, mask });
    let raw = format!(
        r#"{{"actual":"{actual}","nominal":"{nominal}","alignment":"{alignment}","nominal_selection":"{faces}","method":"shortest","max_distance":{max_distance},"max_angle":3}}"#
    );
    let CValue::Obj(mut all) = p.invoke_mcp("compare_surface_cad", raw.as_bytes()).unwrap() else { panic!() };
    all.remove("report").unwrap()
}

#[test]
fn the_search_radius_is_not_the_largest_distance() {
    let far = exact(-1.5) * 1e-3;
    let report = report(0.005);
    println!("true largest distance {far} m\nreport {report:?}");
    let CValue::Obj(all) = report else { panic!() };
    // What the smallest, largest and mean value stand for.
    let CValue::Str(of) = &all["statistics_of"] else { panic!("nothing said of the statistics") };
    assert!(of.contains("are of 57 of 60; 3 have none"), "{of}");
    let CValue::Obj(lost) = &all["not_judged"] else { panic!("nothing said of the three points") };
    match lost.get("largest_distance") {
        Some(CValue::Num(d)) => assert!((d - far).abs() < 1e-6, "said {d} m, true {far} m"),
        // Not to know it is right too, as long as that is said.
        _ => assert!(all.contains_key("attention") || lost.contains_key("no_answer"), "not a word that it is unknown"),
    }
}
