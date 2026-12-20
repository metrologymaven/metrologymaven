//! Face reports as seen through the same project bus used by the CLI.
#![allow(clippy::unwrap_used, clippy::panic)]
mod common;
use common::{new_project, obj, plain_host, roots, send, temp_dir, tracker};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{inspection::Inputs, Composition, InProcessHost, ProjectRef};
use fid_construct::{
    auto_face::{NominalFaceView, PointsView, Recognition},
    auto_pair::{ConflictRule, NominalPrimitive, PairParams},
    compound::Geometry,
    contract::{ElementGeom, ElementId},
};
use fid_store::OpenMode;
use fid_surface::Outcome;

fn faces(points: &'static [f64]) -> Vec<V> {
    let base = temp_dir("auto-face");
    new_project(&base);
    let cad = ElementId::from_bytes([1; 16]).unwrap();
    let cloud = ElementId::from_bytes([2; 16]).unwrap();
    let plane = |id: u128, z| NominalFaceView {
        face_id: id.to_be_bytes(),
        area_m2: 1.,
        merged_group: None,
        recognition: Recognition::Recognised(NominalPrimitive::Plane { origin: [0., 0., z], normal: [0., 0., 1.] }),
    };
    let mut inputs = Inputs::default();
    let rows =
        vec![plane(3, 1.), NominalFaceView { recognition: Recognition::NotRecognised, ..plane(2, 0.) }, plane(1, 0.)];
    inputs.geometry.elements.insert(cad, Geometry::Faces(rows).input());
    inputs.geometry.elements.insert(cloud, ElementGeom::Points(PointsView::new(points, None).unwrap()));
    inputs.geometry.pairing = Some(PairParams::new(1e-4, 0.01, 2, ConflictRule::Nearest).unwrap());
    let mut host = InProcessHost::with_host(
        plain_host(),
        PortKind::Cli,
        roots("work", "export", &base),
        Composition::workspace().unwrap().with_inspection(inputs),
    )
    .unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let params = obj(&[
        ("inputs", V::Arr(vec![V::Str(cad.to_text()), V::Str(cloud.to_text())])),
        ("kinds", V::Arr(vec![V::Str("plane".into())])),
    ]);
    let env = send(&mut tracker(host.into_transport()), "construct.auto_from_cad@1", params);
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    let Some(V::Obj(receipt)) = env.result else { panic!() };
    let V::Obj(result) = &receipt["result"] else { panic!() };
    let V::Arr(rows) = &result["faces"] else { panic!() };
    rows.clone()
}

#[test]
fn cad_reports_created_and_skipped_faces_in_id_order() {
    let rows = faces(&[0., 0., 0., 1., 0., 0., 0., 0., 1.]);
    let created = |id: u128, index, status: &str, count| {
        obj(&[
            ("face_id", V::Str(format!("{id:032x}"))),
            ("outcome", V::Str("created".into())),
            ("element_index", V::Num(index)),
            ("pairing", obj(&[("status", V::Str(status.into())), ("count", V::Num(count))])),
        ])
    };
    let skipped = obj(&[
        ("face_id", V::Str("00000000000000000000000000000002".into())),
        ("outcome", V::Str("not_recognised".into())),
    ]);
    assert_eq!(rows, [created(1, 0., "paired", 2.), skipped, created(3, 1., "unpaired", 1.)]);
    let empty = faces(&[]);
    for index in [0, 2] {
        let V::Obj(row) = &empty[index] else { panic!() };
        assert_eq!(row["pairing"], obj(&[("status", V::Str("no_actual_data".into()))]));
    }
}
