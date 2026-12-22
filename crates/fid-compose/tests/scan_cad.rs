//! Scan commands against a nominal CAD body of the project's geometry, over the project bus
//! (`SCAN.CMP.FIELD`, `SCAN.SECT.CUT`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
use common::{journal_headers, new_project, obj, plain_host, roots, send, temp_dir, text_at, tracker, Track};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cad::{body_digest, encode};
use fid_geo_cmd::scan_def::text;
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{Aabb, CadBodyRef, GeometryElement};
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::{collections::BTreeMap, path::Path, sync::Arc};
use synth::{step_plate, step_plate_body, DEPTH, FRAME, STEPS, WIDTH};

/// How much thicker the scanned part is.
const EXCESS: f64 = 2e-5;

/// Element 1 is the CAD body, element 2 the mesh of a thicker part. `intact` is whether the stored body
/// is the one the project names.
fn session(base: &Path, intact: bool) -> Track {
    let composition = Composition::workspace().unwrap().with_geometry_loader(move |_, state| {
        let body = step_plate_body();
        let digest = body_digest(&body);
        let mut bytes = encode(&body);
        if !intact {
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
        }
        state.source = Arc::new(BTreeMap::from([(digest, bytes)]));
        let bounds = Aabb::new([0.; 3], [3. * WIDTH, DEPTH, STEPS[2]]);
        let cad = GeometryElement::CadBody(CadBodyRef::new(FRAME, *body.id(), digest, bounds.unwrap()));
        let mesh = GeometryElement::Mesh(step_plate(5, STEPS.map(|z| z + EXCESS), |_, _| false).0);
        for (key, element) in [(1, cad), (2, mesh)] {
            let id = Uuid::from_u128(key);
            let facts = ElementFacts::of(&element).unwrap();
            let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: Some(id.to_string()) };
            state.tree.insert(id, TreeEntry::Geometry(Box::new(entry)));
        }
        Ok(())
    });
    let mut h =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn commit(t: &mut Track, command: &str, params: &[(&str, V)]) -> V {
    let response = send(t, command, obj(params));
    assert_eq!(response.outcome, Outcome::Committed, "{command}: {response:?}");
    response.result.unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    let V::Obj(o) = v else { panic!() };
    o.get(k).unwrap_or_else(|| panic!("{k}: {v:?}"))
}
fn number(v: &V, k: &str) -> f64 {
    let V::Num(x) = at(v, k) else { panic!() };
    *x
}
fn element(result: &V) -> V {
    let V::Arr(outputs) = at(result, "outputs") else { panic!() };
    text(&text_at(&outputs[0], &["element"]).unwrap())
}

#[test]
fn a_scan_is_compared_with_the_cad_body_of_the_project() {
    let base = temp_dir("scan-cad");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, true);

    // A section along the steps: the top is 0.02 mm high everywhere, the bottom fits.
    let definition = text("single:y=0.01");
    let section = [("definition", definition), ("actual", id(2)), ("nominal", id(1))];
    let made = commit(&mut t, "compare.section_create@1", &section);
    let compare = [("section", element(&made)), ("spacing", V::Num(5e-4)), ("max_distance", V::Num(1e-4))];
    let compared = commit(&mut t, "compare.section_compare@1", &compare);
    let V::Arr(planes) = at(at(&compared, "report"), "planes") else { panic!() };
    assert_eq!(planes.len(), 1);
    assert!((number(&planes[0], "max") - EXCESS).abs() < 1e-12 && number(&planes[0], "min").abs() < 1e-12);

    let surface = [
        ("actual", id(2)),
        ("nominal", id(1)),
        ("alignment", text("none")),
        ("method", text("normal")),
        ("max_distance", V::Num(1e-4)),
        ("max_angle", V::Num(0.5)),
    ];
    let field = commit(&mut t, "compare.surface_cad@1", &surface);
    let report = at(&field, "report");
    assert!(number(report, "valid") > 3000. && number(report, "no_match") == 0.);
    drop(t);

    // The project opens again and gives the same answers.
    let mut t = session(&base, true);
    assert_eq!(commit(&mut t, "compare.section_compare@1", &compare), compared);
    assert_eq!(commit(&mut t, "compare.surface_cad@1", &surface), field);
    assert_eq!(journal_headers(&dir).len(), 5);
}

#[test]
fn a_damaged_cad_body_is_refused() {
    let base = temp_dir("scan-cad-damaged");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, false);
    let section = [("definition", text("single:y=0.01")), ("nominal", id(1))];
    let answer = send(&mut t, "compare.section_create@1", obj(&section));
    assert_eq!(answer.outcome, Outcome::Failed);
    assert!(format!("{answer:?}").contains("body_corrupt"), "{answer:?}");
    assert_eq!(journal_headers(&dir).len(), 0);
}
