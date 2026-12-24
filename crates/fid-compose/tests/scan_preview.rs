//! GPU-resident preview on the project bus and its transport bound.
#![allow(clippy::unwrap_used, clippy::panic)]
mod common;
use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{scan::PreviewSink, Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_geo_frame::Rigid;
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_project::Uuid;
use fid_scan_cmd::{Cloud, Element};
use fid_scan_preview::display::Resident;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Sink(Mutex<Option<Arc<Resident>>>);
impl PreviewSink for Sink {
    fn present(&self, frame: Arc<Resident>) {
        *self.0.lock().unwrap() = Some(frame);
    }
}

fn run(n: usize, gpu: bool) {
    let base = temp_dir(if gpu { "scan-preview" } else { "scan-limit" });
    let dir = new_project(&base);
    let sink = Arc::new(Sink::default());
    let listener = sink.clone();
    let (actual, nominal, alignment) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    let composition = Composition::workspace().unwrap().with_scan_loader(move |_, inputs| {
        let frame = FrameRef::from_bytes([1; 16]);
        let plate = Mesh::from_points(frame, &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2]]).unwrap();
        let points = (0..n).map(|i| [0.01, (i as f64 + 1.) / (2. * n as f64), 0.00015]).collect::<Vec<_>>();
        let c = PointCloud::from_points(frame, &points).unwrap();
        inputs.project.elements.insert(actual, Element::Cloud(Box::new(Cloud::new(c))));
        inputs.project.elements.insert(nominal, Element::Mesh(Box::new(plate)));
        inputs.project.elements.insert(alignment, Element::Alignment { from: frame, to: frame, pose: Rigid::IDENTITY });
        inputs.preview_sink = Some(listener.clone());
        Ok(())
    });
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let mut t = tracker(host.into_transport());
    let mut request = |mode: &str| {
        send(
            &mut t,
            "compare.surface_preview@1",
            obj(&[
                ("actual", text(&actual.to_string())),
                ("nominal", text(&nominal.to_string())),
                ("alignment", text(&alignment.to_string())),
                ("method", text("shortest")),
                ("max_distance", V::Num(0.001)),
                ("max_angle", V::Num(1.)),
                ("mode", text(mode)),
            ]),
        )
    };
    let read = request("readback_field");
    assert!(sink.0.lock().unwrap().is_none());
    if gpu {
        assert_eq!(read.outcome, Outcome::Computed, "{read:?}");
        let V::Obj(field) = read.result.unwrap() else { panic!() };
        let V::Arr(values) = &field["values"] else { panic!() };
        assert_eq!(values.len(), n);
        let V::Obj(placed) = &field["alignment"] else { panic!() };
        assert_eq!(placed["alignment"], text(&alignment.to_string()));
        let display = request("gpu_display");
        assert_eq!(display.outcome, Outcome::Computed, "{display:?}");
        let V::Obj(info) = display.result.unwrap() else { panic!() };
        assert_eq!(info["point_count"], V::Num(n as f64));
        assert_eq!(info["preview"], V::Bool(true));
        assert!(!info.contains_key("values"));
        let frame = sink.0.lock().unwrap().clone().unwrap();
        assert_eq!(frame.display.point_count(), n as u32);
        assert_eq!(frame.targets.width(), 960);
    } else {
        assert_eq!(read.outcome, Outcome::Failed, "{read:?}");
        assert!(format!("{read:?}").contains("readback_limit"), "{read:?}");
    }
    assert_eq!(journal_headers(&dir).len(), 0);
}

#[test]
fn readback_refused_before_adapter_work_if_it_exceeds_the_transport() {
    run(20000, false);
}
/// The bus refuses a result with a member that the definition does not have. Every preview says what the
/// scan was placed with, so both forms of its result require that; no GPU is needed to see it.
#[test]
fn both_forms_of_a_preview_have_to_say_the_alignment() {
    let defs = fid_scan_preview::command_defs().unwrap();
    let V::Obj(schema) = &defs[0].result_schema else { panic!() };
    let V::Arr(forms) = &schema["oneOf"] else { panic!() };
    assert_eq!(forms.len(), 2);
    for form in forms {
        let V::Obj(form) = form else { panic!() };
        let V::Obj(members) = &form["properties"] else { panic!() };
        assert!(members.contains_key("alignment"), "{:?}", members.keys());
        // Without it the bus refuses the result: a preview cannot forget to say it.
        let V::Arr(required) = &form["required"] else { panic!() };
        assert!(required.contains(&text("alignment")), "{required:?}");
    }
}
#[test]
#[ignore = "requires a native GPU or software adapter"]
fn resident_preview_renders_a_viewport_without_publishing_field_values() {
    run(64, true);
}

#[test]
fn viewport_bins_match_a_cancellable_project_command_and_are_cached() {
    use fid_compose::scan::Snapshot;
    use fid_jobs::{JobState, Jobs, JobsConfig, NullLifecycleSink};
    use fid_overlay::cmap::{
        rebin::{Error, Viewport},
        spec::{Catalogue, Maps, Resolution},
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        time::Duration,
    };

    let mut project = fid_scan_cmd::Project::default();
    let (actual, nominal, alignment) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    let frame = FrameRef::from_bytes([1; 16]);
    let nominal_mesh = Mesh::from_points(frame, &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2]]).unwrap();
    let actual_mesh =
        Mesh::from_points(frame, &[[0.1, 0.1, -0.0003], [0.5, 0.1, 0.], [0.1, 0.5, 0.0006]], &[[0, 1, 2]]).unwrap();
    project.elements.insert(actual, Element::Mesh(Box::new(actual_mesh)));
    project.elements.insert(nominal, Element::Mesh(Box::new(nominal_mesh)));
    project.elements.insert(alignment, Element::Alignment { from: frame, to: frame, pose: Rigid::IDENTITY });
    let raw = format!(
        r#"{{"actual":"{actual}","nominal":"{nominal}","alignment":"{alignment}","method":"normal","max_distance":0.005,"max_angle":1}}"#
    );
    project.invoke_mcp("compare_surface_cad", raw.as_bytes()).unwrap();
    let field = project.journal[0].outputs[0].0;
    let key = field.to_string();
    let mut maps = Maps::new(
        project.namespace,
        BTreeSet::from([key.clone()]),
        Catalogue::shipped(Resolution::FiveStepCvd).unwrap(),
    );
    maps.set_colormap_json(&key, include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    let snapshot = Arc::new(Snapshot {
        buried: Default::default(),
        project,
        color_maps: BTreeMap::from([(field, maps.get(&key).unwrap().clone())]),
        usual_maps: Default::default(),
        map_order: vec![field],
        unjudged: Default::default(),
        reversed: Default::default(),
        chunks: Default::default(),
        unread: Default::default(),
        called: BTreeMap::new(),
    });
    let jobs = Jobs::new(JobsConfig { max_running: 1, ..Default::default() }, Arc::new(NullLifecycleSink)).unwrap();
    let mut viewport = Viewport::default();
    let (id, request) = snapshot.schedule_rebin(field, &mut viewport, &jobs, Default::default()).unwrap().unwrap();
    assert_eq!(jobs.wait(id, Duration::from_secs(30)).unwrap().state, JobState::Succeeded);
    let bins = jobs.take_result(id).unwrap();
    let command = format!(r#"{{"field":"{key}","bands":[-0.0005,-0.0002,0.0002,0.0005],"summary_only":false}}"#);
    let expected = snapshot.project.invoke_surface_bin(command.as_bytes(), &|| false).unwrap();
    let report = bins.canonical_json().unwrap();
    assert_eq!(fid_canon::parse_with_limits(&report, report.len(), 8).unwrap(), expected);
    assert_eq!(request.run(snapshot.as_ref(), &|| true).unwrap_err(), Error::Cancelled);
    assert_eq!(
        snapshot.project.invoke_surface_bin(command.as_bytes(), &|| true).unwrap_err().code,
        Error::Cancelled.code()
    );
    assert!(viewport.complete(request, Ok(bins)));
    assert!(snapshot.schedule_rebin(field, &mut viewport, &jobs, Default::default()).unwrap().is_none());
    assert_eq!(snapshot.project.journal.len(), 1);
}
