//! `capture.render_animation@1` and `capture.attach_segment@1` on a real project: VIZ.CAPTURE.ANIM
//! AC-1, AC-2, AC-5, the chain from two imported meshes to a drawn colour map, and the journal
//! entries of a video. The tests that draw are ignored by default and fail without a Vulkan adapter.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod common;
use common::*;
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue as V;
use fid_capture::rec::policy::{Permission, Policy, Recording, RecordingPolicy};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{FrameRef, GeometryElement, Mesh};
use fid_io_mesh::tmf;
use fid_io_reg::{Budget, Principal};
use fid_project::Uuid;
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, Digest};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn n(v: f64) -> V {
    V::Num(v)
}
/// The cube of `fixtures/viz/golden-cube`: corners at one metre from the origin on every axis.
fn cube() -> Mesh {
    let points: Vec<[f64; 3]> =
        (0..8).map(|i| std::array::from_fn(|k| if i >> k & 1 == 1 { 1. } else { -1. })).collect();
    let mut faces = vec![];
    for axis in 0..3 {
        for side in 0..2u64 {
            let at = |a: u64, b: u64| side << axis | a << ((axis + 1) % 3) | b << ((axis + 2) % 3);
            let q = [at(0, 0), at(1, 0), at(1, 1), at(0, 1)];
            let [a, b, c, d] = if side == 1 { q } else { [q[0], q[3], q[2], q[1]] };
            faces.extend([[a, b, c], [a, c, d]]);
        }
    }
    Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap()
}
fn session(base: &Path, policy: Option<Policy>) -> Track {
    tracker(open(base, PortKind::Cli, policy).into_transport())
}
fn open(base: &Path, port: PortKind, policy: Option<Policy>) -> InProcessHost {
    let mut h = unopened(base, port, policy);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    h
}
/// A host whose project gets the cube when it is opened, with `main` as `fixtures/viz/golden-cube/view.json` has it.
fn unopened(base: &Path, port: PortKind, policy: Option<Policy>) -> InProcessHost {
    let id = Uuid::from_u128(1);
    let mut viewports = fid_view::named::Store::default();
    let main = include_bytes!("../../../fixtures/viz/golden-cube/view.json");
    viewports.viewports.insert("main".into(), fid_view::state::parse_canonical(main).unwrap());
    let encoder = || -> Box<dyn fid_capture_video::encode::SegmentEncoder> { Box::new(Times::default()) };
    let composition = Composition::workspace().unwrap().with_viewports(viewports).with_video_encoder(encoder);
    let mut composition = composition.with_geometry_loader(move |_, state| {
        let element = GeometryElement::Mesh(cube());
        let facts = ElementFacts::of(&element).unwrap();
        let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: None };
        state.tree.insert(id, TreeEntry::Geometry(Box::new(entry)));
        Ok(())
    });
    if let Some(p) = policy {
        composition = composition.with_capture_policy(RecordingPolicy::from_policy(p));
    }
    let root = |id: &str, path: &Path| {
        obj(&[("id", text(id)), ("kind", text("export")), ("path", text(path.to_str().unwrap()))])
    };
    let mut roots = vec![root("work", base)];
    if base.join("out").is_dir() {
        roots.push(root("exports", &base.join("out")));
    }
    let roots = fid_bus::policy::fs::Roots::from_value(&V::Arr(roots)).unwrap();
    InProcessHost::with_host(plain_host(), port, roots, composition).unwrap()
}
fn turntable(frames: f64, more: &[(&str, V)]) -> V {
    let mut all = vec![
        ("turntable", V::Bool(true)),
        ("axis", text("0,0,0:0,0,1")),
        ("angle", text("360")),
        ("frames", n(frames)),
        ("width", n(320.)),
        ("height", n(240.)),
        ("start_view", text("fit:isometric")),
    ];
    all.extend(more.iter().cloned());
    obj(&all)
}
const RENDER: &str = "capture.render_animation@1";
fn object(dir: &Path, key: &str) -> Vec<u8> {
    Store::open(dir, OpenMode::Read).unwrap().blobs().read_object(&Digest::parse(key).unwrap(), 1 << 28).unwrap()
}
fn manifest(dir: &Path, e: &Envelope) -> std::collections::BTreeMap<String, V> {
    let key = text_at(e.result.as_ref().unwrap(), &["manifest_digest"]).unwrap();
    let V::Obj(m) = fid_canon::parse(&object(dir, &key)).unwrap() else { panic!() };
    m
}
fn command_of(header: &V) -> Option<String> {
    text_at(header, &["command", "id"])
}

#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn ac1_ac2_a_36_frame_turntable_is_stored_once_per_frame_and_repeats() {
    let base = temp_dir("capture-turntable");
    let dir = new_project(&base);
    let first = send(&mut session(&base, None), RENDER, turntable(36., &[]));
    assert_eq!(first.outcome, Outcome::Committed, "{first:?}");
    let m = manifest(&dir, &first);
    let V::Arr(frames) = &m["frames"] else { panic!() };
    assert_eq!((frames.len(), &m["frame_count"]), (36, &n(36.)));
    let mut seen = std::collections::BTreeSet::new();
    for f in frames {
        let png = object(&dir, &text_at(f, &["image"]).unwrap());
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        seen.insert(text_at(f, &["image"]).unwrap());
        let V::Obj(f) = f else { panic!() };
        assert!(matches!(&f["camera"], V::Obj(c) if c.contains_key("eye_m")));
    }
    // Every quarter turn of a cube looks the same, to the pixel.
    assert_eq!(seen.len(), 9);
    assert_eq!(text_at(&frames[1], &["image"]), text_at(&frames[10], &["image"]));
    // One entry for the whole sequence, and the same manifest again from a new session.
    assert_eq!(journal_headers(&dir).len(), 1);
    let again = send(&mut session(&base, None), RENDER, turntable(36., &[]));
    assert_eq!(first.result, again.result);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn ac5_refusals_journal_nothing() {
    let base = temp_dir("capture-refusal");
    let dir = new_project(&base);
    let mut t = session(&base, None);
    let refused = |t: &mut Track, params: V, reason: &str| {
        let e = send(t, RENDER, params);
        assert_eq!(e.outcome, Outcome::Failed, "{reason}: {e:?}");
        assert!(format!("{e:?}").contains(reason), "{reason}: {e:?}");
    };
    refused(&mut t, turntable(5000., &[]), "AnimationTooLarge");
    // 3600 frames of 1024 x 768 are allowed, but not when nine times as many pixels are rendered.
    let large = [("width", n(1024.)), ("height", n(768.)), ("supersample", n(3.))];
    refused(&mut t, turntable(3600., &large), "AnimationTooLarge");
    refused(&mut t, turntable(4., &[("axis", text("0,0,0:0,0,0"))]), "InvalidAxis");
    refused(&mut t, turntable(4., &[("start_view", text("nowhere"))]), "UnknownView");
    refused(&mut t, turntable(4., &[("width", n(9000.))]), "SizeExceedsAdapterLimit");
    refused(&mut t, turntable(4., &[("legend", V::Bool(true))]), "legend needs field");
    refused(&mut t, turntable(4., &[("field", text(&Uuid::from_u128(5).to_string()))]), "unknown_field");
    refused(&mut t, turntable(4., &[("views", V::Arr(vec![text("main"), text("main")]))]), "either turntable or views");
    drop(t);
    let video = turntable(4., &[("video_fps", n(4.))]);
    refused(&mut files(&base), video, "NoVideoEncoder");
    let allowed = Policy {
        recording: Some(Recording::Allowed),
        window_capture: Some(Permission::Allowed),
        screenshots: Some(Permission::Allowed),
        retention_days: Some(0),
    };
    let forbidden = Policy { screenshots: Some(Permission::Forbidden), ..allowed };
    refused(&mut session(&base, Some(forbidden)), turntable(4., &[]), "PolicyForbidden");
    let forbidden = Policy { recording: Some(Recording::Forbidden), ..allowed };
    refused(&mut session(&base, Some(forbidden)), turntable(4., &[("video_fps", n(4.))]), "PolicyForbidden");
    refused(&mut session(&base, Some(Policy::default())), turntable(4., &[]), "PolicyForbidden");
    assert!(journal_headers(&dir).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

const SHOT: &str = "capture.take_screenshot@1";
fn shot(view: &str, w: f64, h: f64) -> V {
    obj(&[("view", text(view)), ("width", n(w)), ("height", n(h)), ("background", text("solid:#ffffff"))])
}

/// `VIZ.CAPTURE.SHOT` AC-1, the digests of AC-2, and the same picture from a new session (AC-3).
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_screenshot_is_stored_bound_to_what_it_shows_and_repeats() {
    let base = temp_dir("capture-shot");
    let dir = new_project(&base);
    let e = send(&mut session(&base, None), SHOT, shot("main", 800., 600.));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let result = e.result.clone().unwrap();
    let image = text_at(&result, &["image_digest"]).unwrap();
    let png = object(&dir, &image);
    assert_eq!(Digest::from_bytes(fid_canon::digest_bytes(&png).0).as_str(), image);
    assert_eq!((&png[..8], &png[16..24]), (&b"\x89PNG\r\n\x1a\n"[..], &[0, 0, 3, 32, 0, 0, 2, 88][..]));
    assert!(text_at(&result, &["mono_ns"]).unwrap().parse::<u64>().unwrap() > 0);

    // The manifest names the picture, the scene and the very view that was asked for.
    let m = V::Obj(manifest(&dir, &e));
    assert_eq!(text_at(&m, &["image_digest"]), Some(image.clone()));
    let bytes = include_bytes!("../../../fixtures/viz/golden-cube/view.json");
    let mut main = fid_view::state::parse_canonical(bytes).unwrap();
    (main.viewport.width_px, main.viewport.height_px) = (800, 600);
    assert_eq!(text_at(&m, &["view_digest"]).as_deref(), Some(main.digest().unwrap().as_str()));
    for key in ["scene_digest", "kernel_manifest"] {
        Digest::parse(&text_at(&m, &[key]).unwrap()).unwrap();
    }

    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), 1);
    assert_eq!(command_of(&headers[0]).as_deref(), Some("capture.take_screenshot"));
    let again = send(&mut session(&base, None), SHOT, shot("main", 800., 600.));
    assert_eq!(text_at(&again.result.unwrap(), &["image_digest"]), Some(image));
    std::fs::remove_dir_all(base).unwrap();
}

/// `VIZ.CAPTURE.SHOT` AC-4, and requests that are refused rather than half met.
#[test]
fn screenshot_refusals_journal_nothing() {
    let base = temp_dir("capture-shot-refusal");
    let dir = new_project(&base);
    let refused = |policy: Option<Policy>, params: V, reason: &str| {
        let e = send(&mut session(&base, policy), SHOT, params);
        assert_eq!(e.outcome, Outcome::Failed, "{reason}: {e:?}");
        assert!(format!("{e:?}").contains(reason), "{reason}: {e:?}");
    };
    let forbidden = Policy {
        recording: Some(Recording::Allowed),
        window_capture: Some(Permission::Allowed),
        screenshots: Some(Permission::Forbidden),
        retention_days: Some(0),
    };
    refused(Some(forbidden), shot("main", 800., 600.), "PolicyForbidden");
    refused(Some(Policy::default()), shot("main", 800., 600.), "PolicyForbidden");
    refused(None, shot("main", 8., 600.), "SizeExceedsAdapterLimit");
    refused(None, shot("nowhere", 800., 600.), "UnknownView");
    let V::Obj(mut p) = shot("main", 800., 600.) else { panic!() };
    p.insert("overlays".into(), obj(&[("labels", V::Bool(true))]));
    refused(None, V::Obj(p), "labels need field");
    assert!(journal_headers(&dir).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

/// Half of `VIZ.CAPTURE.SHOT` AC-5: an agent's picture never lands on `main`. The host names no
/// agent client yet, so the bus has no branch of the agent to put it on and refuses the call.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn an_agent_screenshot_never_lands_on_main() {
    let base = temp_dir("capture-shot-agent");
    let dir = new_project(&base);
    let e = send(&mut tracker(open(&base, PortKind::Mcp, None).into_transport()), SHOT, shot("main", 64., 48.));
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    assert!(format!("{e:?}").contains("agent_write_forbidden"), "{e:?}");
    assert!(journal_headers(&dir).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_video_is_attached_by_internal_entries_that_name_what_is_stored() {
    let base = temp_dir("capture-video");
    let dir = new_project(&base);
    let small = [("width", n(64.)), ("height", n(48.)), ("video_fps", n(1.))];
    // 12 frames at one per second: a segment closes at the first frame 10 s after its first.
    let done = send(&mut session(&base, None), RENDER, turntable(12., &small));
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let V::Obj(result) = done.result.clone().unwrap() else { panic!() };
    let V::Arr(segments) = &result["segments"] else { panic!() };
    assert_eq!(segments.len(), 2);
    let headers = journal_headers(&dir);
    let ids: Vec<_> = headers.iter().map(|h| command_of(h).unwrap()).collect();
    assert_eq!(ids, ["capture.render_animation", "capture.attach_segment", "capture.attach_segment"]);
    for (i, (s, frames)) in segments.iter().zip([10., 2.]).enumerate() {
        let webm = object(&dir, &text_at(s, &["segment"]).unwrap());
        assert_eq!(webm.len(), frames as usize * 8);
        let V::Obj(m) = fid_canon::parse(&object(&dir, &text_at(s, &["manifest"]).unwrap())).unwrap() else { panic!() };
        assert_eq!((&m["frame_count"], &m["seq"], &m["source"]), (&n(frames), &n(i as f64), &text("animation")));
        assert_eq!(
            (&m["recording_id"], m["segment_sha256"].clone()),
            (&result["recording_id"], text(&text_at(s, &["segment"]).unwrap()))
        );
    }
    // No surface offers the internal command, and it attaches nothing that is not there.
    let def = fid_view_defs::capture::command_defs().unwrap().remove(1);
    assert!(def.exposure.is_empty());
    let fake = obj(&[
        ("recording_id", result["recording_id"].clone()),
        ("seq", n(0.)),
        ("source", text("animation")),
        ("segment", text(Digest::from_bytes([3; 32]).as_str())),
        ("manifest", text(&text_at(&segments[0], &["manifest"]).unwrap())),
    ]);
    assert_eq!(send(&mut session(&base, None), "capture.attach_segment@1", fake).outcome, Outcome::Failed);
    assert_eq!(journal_headers(&dir).len(), 3);

    // `VIZ.CAPTURE.VIDEO.VERIFY` through the command: all as stored, then one byte changed.
    let verify = |id: V| send(&mut session(&base, None), "capture.verify_media@1", obj(&[("recording", id)]));
    let states = |e: Envelope| {
        assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
        let V::Obj(r) = e.result.unwrap() else { panic!() };
        assert_eq!((&r["chain"], &r["gaps"]), (&text("ok"), &V::Arr(vec![])));
        let V::Arr(rows) = &r["segments"] else { panic!() };
        rows.iter().map(|r| text_at(r, &["segment"]).unwrap() + &text_at(r, &["manifest"]).unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(states(verify(result["recording_id"].clone())), ["okok", "okok"]);
    let digest = Digest::parse(&text_at(&segments[1], &["segment"]).unwrap()).unwrap();
    let file = Store::open(&dir, OpenMode::Read).unwrap().blobs().path_of(&digest);
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[0] ^= 1;
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, bytes).unwrap();
    assert_eq!(states(verify(result["recording_id"].clone())), ["okok", "tamperedok"]);
    assert_eq!(verify(text(&Uuid::from_u128(5).to_string())).outcome, Outcome::Failed);
    assert_eq!(journal_headers(&dir).len(), 3, "a check is not journaled");
    std::fs::remove_dir_all(base).unwrap();
}

struct NoFiles;
impl fid_cli::args::HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}
/// Runs a `fid` command line in a host of its own.
fn line(h: InProcessHost, command: &str) -> Envelope {
    use fid_cli::{args::Args, dispatch::Dispatch, gate::PreSend, target};
    let argv: Vec<String> = command.split(' ').map(str::to_owned).collect();
    let tree = fid_compose::workspace_tree().unwrap();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let timeout = std::time::Duration::from_secs(120);
    let d = Dispatch { tree: &tree, version: "0.0.1", args: &mut args, gate: &PreSend, timeout };
    let connector = Box::new(fid_compose::HostConnector::new(h).unwrap());
    let (clock, keys) = (fid_surface::jobs::InstantClock::new(), fid_surface::jobs::SystemKeySource::new());
    let (mut out, mut err) = (vec![], vec![]);
    target::run(d, &argv, None, connector, clock, keys, &mut (), &mut out, &mut err);
    let out = out.strip_suffix(b"\n").unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&err)));
    Envelope::decode(out).unwrap()
}

/// The command lines of the nodes, word for word: SHOT AC-1, ANIM AC-1 and AC-5, EXPORT AC-1 with
/// two screenshots and a frame sequence, EXPORT AC-2, VERIFY AC-1, and EXPORT AC-4 from an agent.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_command_lines_of_the_nodes_work() {
    let base = temp_dir("capture-lines");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("out")).unwrap();
    let run = |command: &str, outcome: Outcome| {
        let e = line(unopened(&base, PortKind::Cli, None), &format!("{command} --project root:work/p --json"));
        assert_eq!(e.outcome, outcome, "{command}: {e:?}");
        e
    };
    let shot = "capture take-screenshot --view main --width 800 --height 600 --background solid:#ffffff";
    let image = text_at(&run(shot, Outcome::Committed).result.unwrap(), &["image_digest"]).unwrap();
    assert_eq!(&object(&dir, &image)[1..4], b"PNG");
    run("capture take-screenshot --view fit:front --width 64 --height 48", Outcome::Committed);
    // A length without a unit is refused with an example, before anything runs.
    let bare = "capture render-animation --turntable --axis 0.01,0,0:0,0,1 --width 64 --height 48 --frames 2";
    let said = format!("{:?}", run(bare, Outcome::Failed));
    assert!(said.contains("the length 0.01 has no unit") && said.contains("10mm,0mm,5mm:0,0,1"), "{said}");
    run(&bare.replace("0.01,0,0:", "10mm,0,-0.5in:"), Outcome::Committed);
    let turn = "capture render-animation --turntable --axis 0,0,0:0,0,1 --angle 360 --width 320 --height 240";
    let e = run(&format!("{turn} --frames 36"), Outcome::Committed);
    let V::Arr(frames) = &manifest(&dir, &e)["frames"] else { panic!() };
    assert_eq!(frames.len(), 36);
    assert!(frames.iter().all(|f| text_at(f, &["image"]).is_some()));
    let e = run(&format!("{turn} --frames 5000"), Outcome::Failed);
    assert!(format!("{e:?}").contains("AnimationTooLarge"));
    let small = "capture render-animation --turntable --width 64 --height 48 --frames 2 --video-fps 1";
    let recording = text_at(&run(small, Outcome::Committed).result.unwrap(), &["recording_id"]).unwrap();
    let checked = run(&format!("capture verify-media --recording {recording}"), Outcome::Computed).result.unwrap();
    assert_eq!(text_at(&checked, &["chain"]).as_deref(), Some("ok"));

    let before = journal_headers(&dir).len();
    let e = run("capture export-media --root exports --items all", Outcome::Committed);
    let V::Obj(result) = e.result.unwrap() else { panic!() };
    let V::Arr(files) = &result["files"] else { panic!() };
    // Two pictures and three sequences with their manifests, a video segment with its own, the journal.
    assert_eq!(files.len(), 4 + 37 + 3 + 3 + 2 + 1);
    for f in files {
        let bytes = std::fs::read(base.join("out").join(text_at(f, &["name"]).unwrap())).unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        assert_eq!(text_at(f, &["digest"]).as_deref(), Some(digest.as_str()));
    }
    assert_eq!(journal_headers(&dir).len(), before + 1);
    let e = run("capture export-media --root exports --items all", Outcome::Failed);
    assert!(format!("{e:?}").contains("already exists"), "{e:?}");
    let mut agent = tracker(open(&base, PortKind::Mcp, None).into_transport());
    let raw = obj(&[("root", text("/tmp/out")), ("items", text("all"))]);
    let e = send(&mut agent, "capture.export_media@1", raw);
    assert!(e.outcome == Outcome::Failed && format!("{e:?}").contains("validation"), "{e:?}");
    drop(agent);
    assert_eq!(journal_headers(&dir).len(), before + 1);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn media_and_journal_are_exported_once_into_a_named_root() {
    let base = temp_dir("capture-export");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("out")).unwrap();
    let open = || {
        let root = |id: &str, path: &Path| {
            obj(&[("id", text(id)), ("kind", text("export")), ("path", text(path.to_str().unwrap()))])
        };
        let all = V::Arr(vec![root("work", &base), root("exports", &base.join("out"))]);
        let composition = Composition::workspace().unwrap().with_video_encoder(|| Box::new(Times::default()));
        let composition = composition.with_geometry_loader(|_, state| {
            let element = GeometryElement::Mesh(cube());
            let facts = ElementFacts::of(&element).unwrap();
            let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: None };
            state.tree.insert(Uuid::from_u128(1), TreeEntry::Geometry(Box::new(entry)));
            Ok(())
        });
        let roots = fid_bus::policy::fs::Roots::from_value(&all).unwrap();
        let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let export = |root: &str, items: &str| {
        send(&mut open(), "capture.export_media@1", obj(&[("root", text(root)), ("items", text(items))]))
    };
    let small = [("width", n(64.)), ("height", n(48.)), ("video_fps", n(2.))];
    assert_eq!(send(&mut open(), RENDER, turntable(3., &small)).outcome, Outcome::Committed);
    let e = export("exports", "all");
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let V::Obj(result) = e.result.unwrap() else { panic!() };
    let V::Arr(files) = &result["files"] else { panic!() };
    let names: Vec<_> = files.iter().map(|f| text_at(f, &["name"]).unwrap()).collect();
    // Three frames and their manifest, a segment and its manifest, the journal; nothing else.
    assert_eq!(names.len(), 7, "{names:?}");
    assert_eq!(std::fs::read_dir(base.join("out")).unwrap().count(), 7);
    for f in files {
        let bytes = std::fs::read(base.join("out").join(text_at(f, &["name"]).unwrap())).unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        assert_eq!(text_at(f, &["digest"]).as_deref(), Some(digest.as_str()));
    }
    let journal = names.iter().find(|n| n.ends_with(".jsonl")).unwrap();
    let journal = std::fs::read_to_string(base.join("out").join(journal)).unwrap();
    let segment = names.iter().find_map(|n| n.strip_suffix(".webm")).unwrap();
    let lines = journal.lines().map(|l| fid_canon::parse(l.as_bytes()).unwrap());
    let is_header = |l: &V| text_at(l, &["header", "kind"]).as_deref() == Some("session_header");
    let (headers, lines): (Vec<_>, Vec<_>) = lines.partition(is_header);
    assert_eq!((headers.len(), lines.len()), (1, 2), "the entries before the export, and the header of their session");
    let line = &lines[1];
    assert_eq!(text_at(line, &["header", "command", "id"]).as_deref(), Some("capture.attach_segment"));
    assert_eq!(text_at(line, &["payload", "args", "segment"]), Some(format!("sha256:{segment}")));
    // The export is one entry and lists the same files.
    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), 3);
    assert_eq!(command_of(&headers[2]).as_deref(), Some("capture.export_media"));

    let refused = |e: Envelope, reason: &str| {
        assert_eq!(e.outcome, Outcome::Failed, "{reason}");
        assert!(format!("{e:?}").contains(reason), "{reason}: {e:?}");
    };
    refused(export("exports", "all"), "already exists");
    refused(export("nowhere", "all"), "UnknownRoot");
    refused(export("exports", Digest::from_bytes([9; 32]).as_str()), "UnknownMedia");
    for raw in ["/tmp", "root:exports/x", "../out", "C:\\x"] {
        refused(export(raw, "all"), "validation");
    }
    assert_eq!(journal_headers(&dir).len(), 3);
    assert_eq!(std::fs::read_dir(base.join("out")).unwrap().count(), 7, "no temporary file is left");
    std::fs::remove_dir_all(base).unwrap();
}

// ------------------------------------------------------------------ from files to a colour map

/// The top, front and left of a 40 by 40 by 10 mm block with its corner at the origin. The top has
/// `side * side` points, moved up by `lift` metres at each of them; the whole is then moved.
fn corner(path: &Path, side: usize, lift: impl Fn(f64, f64) -> f64, moved: [f64; 3]) {
    let mut points: Vec<[f64; 3]> = vec![];
    let mut faces = vec![];
    let mut patch = |wide: usize, high: usize, at: &dyn Fn(f64, f64) -> [f64; 3]| {
        let first = points.len();
        for j in 0..high {
            for i in 0..wide {
                let p = at(i as f64 / (wide - 1) as f64, j as f64 / (high - 1) as f64);
                points.push(std::array::from_fn(|k| p[k] + moved[k]));
            }
        }
        for j in 0..high - 1 {
            for i in 0..wide - 1 {
                let a = (first + j * wide + i) as u64;
                let up = a + wide as u64;
                faces.extend([[a, a + 1, up + 1], [a, up + 1, up]]);
            }
        }
    };
    patch(side, side, &|u, v| [0.04 * u, 0.04 * v, lift(0.04 * u, 0.04 * v)]);
    patch(side, 5, &|u, v| [0.04 * u, 0., 0.01 * (v - 1.)]);
    patch(5, side, &|u, v| [0., 0.04 * v, 0.01 * (u - 1.)]);
    write_mesh(path, &points, &faces);
}
fn write_mesh(path: &Path, points: &[[f64; 3]], faces: &[[u64; 3]]) {
    let mesh = Mesh::from_points(FrameRef::from_bytes([0; 16]), points, faces).unwrap();
    // Through the project's own writer and reader.
    let seed =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/component.3mf")).unwrap();
    let mut budget = Budget::new(Principal::Script, &Default::default()).unwrap();
    let mut item = tmf::read(&seed, None, false, &mut budget).unwrap().items.remove(0);
    let mut built = (*item.geometry).clone();
    built.mesh = mesh;
    item.geometry = built.into();
    item.frames = vec![tmf::IDENTITY];
    std::fs::write(path, tmf::write(&[item], None).unwrap()).unwrap();
}
fn files(base: &Path) -> Track {
    tracker(files_host(base).into_transport())
}
fn files_host(base: &Path) -> InProcessHost {
    let mut h = files_closed_under(base, None);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    h
}
fn files_closed(base: &Path) -> InProcessHost {
    files_closed_under(base, None)
}
fn files_under(base: &Path, policy: Option<Policy>) -> InProcessHost {
    let mut h = files_closed_under(base, policy);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    h
}
fn files_closed_under(base: &Path, policy: Option<Policy>) -> InProcessHost {
    let root = |id: &str, kind: &str, path: PathBuf| {
        obj(&[("id", text(id)), ("kind", text(kind)), ("path", text(path.to_str().unwrap()))])
    };
    let mut roots = vec![root("work", "export", base.into()), root("in", "import", base.join("in"))];
    if base.join("out").is_dir() {
        roots.push(root("out", "export", base.join("out")));
    }
    let roots = fid_bus::policy::fs::Roots::from_value(&V::Arr(roots)).unwrap();
    let mut composition = Composition::workspace().unwrap();
    if let Some(p) = policy {
        composition = composition.with_capture_policy(RecordingPolicy::from_policy(p));
    }
    InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap()
}
fn done(base: &Path, command: &str, params: V) -> V {
    // A new process each time, as on the command line: nothing is kept but the journal.
    let e = send(&mut files(base), command, params);
    assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
    e.result.unwrap()
}
/// Imports a file and returns the element that the project then lists and did not list before.
fn import(base: &Path, name: &str) -> String {
    let list = || {
        let e = send(&mut files(base), "project.list_elements@1", obj(&[]));
        let V::Obj(o) = e.result.unwrap() else { panic!() };
        let V::Arr(rows) = &o["elements"] else { panic!() };
        rows.iter().map(|r| text_at(r, &["id"]).unwrap()).collect::<std::collections::BTreeSet<_>>()
    };
    let before = list();
    done(base, tmf::IMPORT, obj(&[("source", text(&format!("root:in/{name}")))]));
    let after = list();
    let mut new = after.difference(&before);
    let id = new.next().unwrap().clone();
    assert!(new.next().is_none());
    id
}

/// The coloured field of the scan against the nominal in `alignment`: element, digest and the parameters.
fn field_in(base: &Path, (scan, nominal): (&str, &str), alignment: &str, reach: f64) -> (String, String, V) {
    let compare = obj(&[
        ("actual", text(scan)),
        ("nominal", text(nominal)),
        ("alignment", text(alignment)),
        ("method", text("shortest")),
        ("max_distance", n(reach)),
        ("max_angle", n(1.)),
    ]);
    let compared = done(base, "compare.surface_cad@1", compare.clone());
    let V::Obj(o) = &compared else { panic!() };
    let V::Arr(outputs) = &o["outputs"] else { panic!() };
    let field = text_at(&outputs[0], &["element"]).unwrap();
    let edges = ["-0.0005", "-0.0001", "0.0001", "0.0005"].map(text).to_vec();
    let spec = obj(&[
        ("mode", text("stepped")),
        ("edges_m", V::Arr(edges)),
        ("display_unit", text("mm")),
        ("palette", obj(&[("id", text("pal.step.cvd")), ("version", n(1.))])),
        ("out_of_range", text("clamp_hatch")),
    ]);
    done(base, "view.set_colormap@1", obj(&[("field", text(&field)), ("spec", spec)]));
    (field, text_at(&outputs[0], &["digest"]).unwrap(), compare)
}

/// Two files, compared where the scan lies in its file and after a best fit: the nominal and the
/// scan, then element and digest of three fields. The last has the pose of the second, but no value
/// where the scan is more than 0.1 mm off.
fn compared(base: &Path) -> (String, String, [(String, String); 3]) {
    std::fs::create_dir(base.join("in")).unwrap();
    // The scan is out of place on every axis; one corner region of its top is 0.2 mm too high.
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    let high = |x, y| if x > 0.0299 && y > 0.0299 { 0.0002 } else { 0. };
    corner(&base.join("in/scan.3mf"), 21, high, [0.0004, -0.0006, 0.0003]);
    let nominal = import(base, "nominal.3mf");
    let scan = import(base, "scan.3mf");
    let fit = obj(&[("measured", text(&scan)), ("reference", text(&nominal)), ("metric", text("point_to_plane"))]);
    let aligned = done(base, "align.run_bestfit@1", fit);
    assert_eq!(text_at(&aligned, &["status"]).as_deref(), Some("ok"), "{aligned:?}");
    let fitted = text_at(&aligned, &["alignment"]).unwrap();
    let unit = V::Arr((0..16).map(|i| text(if i % 5 == 0 { "1" } else { "0" })).collect());
    let as_it_lies = obj(&[
        ("form", text("matrix4")),
        ("order", text("row_major")),
        ("direction", text("data_to_reference")),
        ("matrix", unit),
        ("length_unit", text("mm")),
    ]);
    let as_it_lies = text_at(&done(base, "align.set_matrix@1", as_it_lies), &["alignment"]).unwrap();
    let fields = [(as_it_lies, 0.002), (fitted.clone(), 0.002), (fitted, 0.0001)].map(|(alignment, reach)| {
        let (field, digest, compare) = field_in(base, (&scan, &nominal), &alignment, reach);
        // An element that is not an alignment is refused as one.
        let mut wrong = compare;
        if let V::Obj(o) = &mut wrong {
            o.insert("alignment".into(), text(&nominal));
        }
        assert_eq!(send(&mut files(base), "compare.surface_cad@1", wrong).outcome, Outcome::Failed);
        (field, digest)
    });
    (nominal, scan, fields)
}

/// Without a picture, so without an adapter: every step from the files to the coloured results.
#[test]
fn two_files_are_aligned_and_compared_by_commands_alone() {
    let base = temp_dir("capture-chain");
    let dir = new_project(&base);
    let (_, _, [before, after, narrow]) = compared(&base);
    assert!(before != after && after != narrow);
    let ids: Vec<_> = journal_headers(&dir).iter().map(|h| command_of(h).unwrap()).collect();
    assert_eq!(ids.iter().filter(|c| *c == "compare.surface_cad").count(), 3, "{ids:?}");
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_committed_results_are_drawn_each_with_its_own_legend() {
    let base = temp_dir("capture-drawn");
    let dir = new_project(&base);
    let (nominal, _, [_, (field, after), (narrow, gaps)]) = compared(&base);
    let shown = [("field", text(&field)), ("legend", V::Bool(true)), ("start_view", text("fit:top"))];
    let e = send(&mut files(&base), RENDER, turntable(1., &shown));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let m = manifest(&dir, &e);
    // The legend says what was planted: 21 x 21 points on the top, 6 x 6 of them 0.2 mm high, and
    // 105 on either side. So the pose was found as well.
    let V::Arr(rows) = &m["legend"].clone().into_rows() else { panic!() };
    let counts: Vec<_> = rows.iter().map(|r| text_at(r, &["count"]).unwrap()).collect();
    assert_eq!(counts, ["0", "36", "615", "0", "0"]);
    assert_eq!(m["field_digest"], text(&after));
    // Two different fields in turn: every frame is the one that its field alone has there.
    let alone = |which: (&str, V)| {
        let shown = [which, ("legend", V::Bool(true)), ("start_view", text("fit:top"))];
        let e = send(&mut files(&base), RENDER, turntable(3., &shown));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let said = words(find(e.result.as_ref().unwrap(), "notes").unwrap());
        (manifest(&dir, &e), said.iter().any(|w| w.contains("no room in the key to say \"Grey with slanted lines")))
    };
    let images = |m: &std::collections::BTreeMap<String, V>| -> Vec<String> {
        let V::Arr(f) = &m["frames"] else { panic!() };
        f.iter().map(|f| text_at(f, &["image"]).unwrap()).collect()
    };
    let (one, other) = (alone(("field", text(&narrow))), alone(("field", text(&field))));
    // The key of the first one is full, so the answer says how a back is drawn, and the film is made all the same.
    assert!(one.1 && !other.1);
    let ((one, _), (other, _)) = (one, other);
    let two = alone(("fields", V::Arr(vec![text(&narrow), text(&field)]))).0;
    let (one, other) = (images(&one), images(&other));
    assert_eq!(images(&two), [&one[0], &other[1], &other[2]].map(String::clone));
    assert!(one.iter().all(|i| !other.contains(i)));
    let V::Arr(parts) = &two["parts"] else { panic!() };
    let span = |p: &V| if let V::Obj(p) = p { (p["first_frame"].clone(), p["frame_count"].clone()) } else { panic!() };
    assert_eq!(parts.iter().map(span).collect::<Vec<_>>(), [(n(0.), n(1.)), (n(1.), n(2.))]);
    let named: Vec<_> = parts.iter().map(|p| text_at(p, &["field_digest"]).unwrap()).collect();
    assert_eq!(named, [gaps, after.clone()]);
    let legends: Vec<_> = parts.iter().map(|p| text_at(p, &["legend", "field"]).unwrap()).collect();
    assert_eq!(legends, named);
    let none: Vec<_> = parts.iter().map(|p| text_at(p, &["legend", "no_data"]).unwrap()).collect();
    assert_eq!(none, ["36", "0"], "points without a value are counted, not coloured as good ones");
    for wrong in [vec![text(&field)], vec![text(&field), text(&nominal)]] {
        let e = send(&mut files(&base), RENDER, turntable(3., &[("fields", V::Arr(wrong))]));
        assert_eq!(e.outcome, Outcome::Failed);
    }
    // And the picture shows the two bands in the ratio of their triangles, in the right corner.
    let V::Arr(frames) = &m["frames"] else { panic!() };
    let png = object(&dir, &text_at(&frames[0], &["image"]).unwrap());
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut rgba).unwrap();
    let hue = |want: [i32; 3]| -> Vec<usize> {
        rgba.chunks_exact(4)
            .enumerate()
            .filter(|(i, p)| i % 320 > 150 && (0..3).all(|k| (i32::from(p[k]) - want[k]).abs() < 12))
            .map(|(i, _)| i)
            .collect()
    };
    let (high, fine) = (hue([0xe1, 0x99, 0x56]), hue([0xf5, 0xf5, 0xf5]));
    assert!(high.len() > 300 && fine.len() > 10 * high.len(), "{} {}", high.len(), fine.len());
    let mean = |v: &[usize], f: fn(usize) -> usize| v.iter().map(|&i| f(i)).sum::<usize>() / v.len();
    // From above, up is +y and right is +x.
    assert!(mean(&high, |i| i % 320) > mean(&fine, |i| i % 320) + 20);
    assert!(mean(&high, |i| i / 320) + 20 < mean(&fine, |i| i / 320));
    std::fs::remove_dir_all(base).unwrap();
}

fn alignment_of(base: &Path, field: &str) -> String {
    let e =
        send(&mut files(base), "compare.surface_bin@1", obj(&[("field", text(field)), ("bands", V::Arr(vec![n(0.)]))]));
    text_at(&e.result.unwrap(), &["alignment", "alignment"]).unwrap()
}
fn picture(field: Option<&str>, legend: bool) -> V {
    let mut p = vec![
        ("view", text("fit:top")),
        ("width", n(640.)),
        ("height", n(360.)),
        ("overlays", obj(&[("legend", V::Bool(legend))])),
    ];
    p.extend(field.map(|f| ("field", text(f))));
    obj(&p)
}

/// Without its alignment nothing says where the points of a field belong, so there is no picture of it.
/// Refused before anything is drawn, so this needs no adapter.
#[test]
fn a_field_whose_alignment_is_deleted_is_not_drawn() {
    let base = temp_dir("capture-deleted");
    let dir = new_project(&base);
    let (_, _, [_, (field, _), (other, _)]) = compared(&base);
    let fitted = alignment_of(&base, &field);
    done(&base, "align.delete_alignment@1", obj(&[("alignment", text(&fitted)), ("mode", text("re_parent"))]));
    let before = journal_headers(&dir).len();
    let fields = V::Arr(vec![text(&field), text(&other)]);
    for (command, params) in [
        (SHOT, picture(Some(&field), true)),
        (SHOT, picture(Some(&field), false)),
        (RENDER, turntable(2., &[("fields", fields)])),
    ] {
        let e = send(&mut files(&base), command, params);
        assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
        assert!(format!("{e:?}").contains("alignment_deleted"), "{e:?}");
    }
    assert_eq!(journal_headers(&dir).len(), before);
    std::fs::remove_dir_all(base).unwrap();
}

/// The next part is measured in a stage of its own. A field of the first part is not a statement about
/// what lies in that stage.
#[test]
fn a_field_of_another_stage_is_not_drawn() {
    let base = temp_dir("capture-stage");
    let dir = new_project(&base);
    let made = |command: &str, key: &str, params: V| text_at(&done(&base, command, params), &[key]).unwrap();
    let part = made("project.create_part@1", "part", obj(&[("label", text("Block"))]));
    let revision = obj(&[("part", text(&part)), ("label", text("A"))]);
    let revision = made("project.create_revision@1", "revision", revision);
    let plan = made("project.create_plan@1", "plan", obj(&[("revision", text(&revision))]));
    let run = obj(&[("plan", text(&plan)), ("revision", text(&revision))]);
    let run = made("project.create_run@1", "run", run);
    let stage = |label: &str| made("project.add_stage@1", "stage", obj(&[("run", text(&run)), ("label", text(label))]));
    let stages = [stage("1"), stage("2")];
    let go = |n: usize| done(&base, "project.set_active_stage@1", obj(&[("stage", text(&stages[n]))]));
    go(0);
    let (nominal, scan, [(field, _), ..]) = compared(&base);
    // What was made from the meshes belongs to the stage as they do, over any number of steps. No entry
    // of such a comparison names a value of the stage.
    let smooth = |mesh: &str| {
        let params = obj(&[("mesh", text(mesh)), ("max_displacement", n(0.00001)), ("iterations", n(1.))]);
        let made = done(&base, "mesh.smooth@1", params);
        let V::Arr(outputs) = &find(&made, "outputs").unwrap() else { panic!("{made:?}") };
        text_at(&outputs[0], &["element"]).unwrap()
    };
    let (nominal, once) = (smooth(&nominal), smooth(&scan));
    let twice = smooth(&once);
    let (derived, ..) = field_in(&base, (&twice, &nominal), "none", 0.002);
    let fields = [field, derived];
    let said = fields.each_ref().map(|f| notes(&base, &[("field", text(f))]));
    go(1);
    let before = journal_headers(&dir).len();
    for field in &fields {
        let e = send(&mut files(&base), SHOT, picture(Some(field), true));
        assert!(format!("{e:?}").contains("field_outdated"), "{e:?}");
    }
    assert_eq!(journal_headers(&dir).len(), before);
    // A picture of the whole project is still made, and says it. The scan does not lie in this stage, so it is not in
    // the picture. What was made from it still is, and should go too: nothing would be left to see then.
    let command = CommandId::parse(RENDER).unwrap();
    let params = turntable(4., &[("start_view", text("fit:top"))]);
    let reply = files_host(&base).into_port().call(&BusCall { command, params, dry_run: true });
    assert!(format!("{reply:?}").contains("DryRun"), "{reply:?}");
    let large = [("width", n(640.)), ("height", n(480.))];
    assert!(notes(&base, &large).contains(&"data changed since the comparison".to_owned()));
    go(0);
    assert_eq!(fields.each_ref().map(|f| notes(&base, &[("field", text(f))])), said);
    std::fs::remove_dir_all(base).unwrap();
}

/// The same for files of the other formats, whose elements are bound with more than their digest.
#[test]
fn a_field_of_an_imported_stl_is_drawn_in_its_stage_only() {
    let base = temp_dir("capture-stl");
    new_project(&base);
    let made = |command: &str, key: &str, params: V| text_at(&done(&base, command, params), &[key]).unwrap();
    let part = made("project.create_part@1", "part", obj(&[("label", text("Block"))]));
    let revision = obj(&[("part", text(&part)), ("label", text("A"))]);
    let revision = made("project.create_revision@1", "revision", revision);
    let plan = made("project.create_plan@1", "plan", obj(&[("revision", text(&revision))]));
    let run = obj(&[("plan", text(&plan)), ("revision", text(&revision))]);
    let run = made("project.create_run@1", "run", run);
    let stage = |label: &str| made("project.add_stage@1", "stage", obj(&[("run", text(&run)), ("label", text(label))]));
    let stages = [stage("1"), stage("2")];
    let go = |n: usize| done(&base, "project.set_active_stage@1", obj(&[("stage", text(&stages[n]))]));
    go(0);
    std::fs::create_dir(base.join("in")).unwrap();
    let stl = |name: &str, z: f64| {
        let corners = [[0., 0., z], [40., 0., z], [40., 40., z], [0., 40., z]];
        let mut file = "solid\n".to_owned();
        for t in [[0, 1, 2], [0, 2, 3]] {
            file += "facet normal 0 0 1\nouter loop\n";
            t.map(|i: usize| corners[i]).iter().for_each(|[x, y, z]| file += &format!("vertex {x} {y} {z}\n"));
            file += "endloop\nendfacet\n";
        }
        std::fs::write(base.join("in").join(name), file + "endsolid\n").unwrap();
        let params = obj(&[("source", text(&format!("root:in/{name}"))), ("unit", text("mm"))]);
        let V::Arr(ids) = find(&done(&base, "import.mesh_stl@1", params), "elements").unwrap().clone() else {
            panic!()
        };
        text_at(&ids[0], &[]).unwrap()
    };
    let (nominal, scan) = (stl("nominal.stl", 0.), stl("scan.stl", 0.1));
    let (field, ..) = field_in(&base, (&scan, &nominal), "none", 0.002);
    let shown = [("field", text(&field))];
    assert_eq!(notes(&base, &shown), ["not aligned"]);
    go(1);
    let e = send(&mut files(&base), SHOT, picture(Some(&field), true));
    assert!(format!("{e:?}").contains("field_outdated"), "{e:?}");
    go(0);
    assert_eq!(notes(&base, &shown), ["not aligned"]);
    std::fs::remove_dir_all(base).unwrap();
}

/// Every kind of doubt, by dry runs: they compute the notes without an adapter.
#[test]
fn what_is_doubtful_about_an_alignment_is_said() {
    let base = temp_dir("capture-doubt");
    new_project(&base);
    let (nominal, scan, [(typed, _), (fine, _), _]) = compared(&base);
    let both = (scan.as_str(), nominal.as_str());
    let said = |field: &str| notes(&base, &[("field", text(field))]);
    assert_eq!(said(&fine), [""; 0], "a best fit of this scan raises no question");
    assert_eq!(said(&typed), ["alignment from typed numbers"]);
    assert_eq!(said(&field_in(&base, both, "none", 0.002).0), ["not aligned"]);
    let rough = rough_field(&base, both);
    assert_eq!(said(&rough), ["rough alignment", "alignment from typed numbers"]);
    // All parts of a sequence.
    let two = V::Arr(vec![text(&rough), text(&typed), text(&fine)]);
    assert_eq!(notes(&base, &[("fields", two)]), ["rough alignment", "alignment from typed numbers"]);

    // A frame that was taken from the alignment, and the alignment itself, which then moves.
    let below = alignment_of(&base, &fine);
    let taken = obj(&[("name", text("taken")), ("mode", text("from_alignment")), ("source", text(&below))]);
    let taken = text_at(&done(&base, "align.create_frame@1", taken), &["id"]).unwrap();
    let in_frame = field_in(&base, both, &taken, 0.002).0;
    assert_eq!(said(&in_frame), [""; 0]);
    let parent = alignment_of(&base, &typed);
    done(&base, "align.set_parent@1", obj(&[("alignment", text(&below)), ("parent", text(&parent))]));
    assert_eq!(said(&fine), ["alignment outdated"]);
    assert_eq!(said(&in_frame), ["alignment outdated"]);
    // The alignment is gone. The frame is still there, and still not to be trusted.
    done(&base, "align.delete_alignment@1", obj(&[("alignment", text(&below)), ("mode", text("re_parent"))]));
    assert_eq!(said(&in_frame), ["alignment outdated"]);
    std::fs::remove_dir_all(base).unwrap();
}
/// A step of 0.4 mm on a sheet, looked for within 0.2 mm: the worst points have no value, and the picture, the
/// film, the answer and the manifest say so, with a legend and without.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn points_that_were_not_judged_are_told_of() {
    let base = temp_dir("capture-unjudged");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    corner(&base.join("in/scan.3mf"), 21, |x, _| if x > 0.0301 { 0.0004 } else { 0. }, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.0002).0;
    let far = "105 points not judged: no surface within 0.2 mm".to_owned();
    assert!(notes(&base, &[("field", text(&field))]).contains(&far));
    let whole = notes(&base, &[]);
    assert!(whole.contains(&far) && whole.contains(&"compare again with a larger search distance".to_owned()));
    for (field, legend) in [(Some(field.as_str()), true), (Some(field.as_str()), false), (None, false)] {
        let e = send(&mut files(&base), SHOT, picture(field, legend));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let result = e.result.unwrap();
        assert!(words(find(&result, "notes").unwrap()).contains(&far));
        let of = |key: &str| object(&dir, &text_at(&result, &[key]).unwrap());
        let m = fid_canon::parse(&of("manifest_digest")).unwrap();
        // What is drawn is in the legend or beside it.
        let V::Obj(o) = &m else { panic!() };
        let drawn = if legend { &o["legend"] } else { &m };
        assert!(words(find(drawn, "notes").unwrap()).contains(&far), "{m:?}");
        if !legend {
            let facts = words(find(&m, "facts").unwrap());
            assert!(facts.iter().any(|f| f.starts_with("Largest judged deviation 0.0000")), "{facts:?}");
            assert!(facts.contains(&"0 of 546 judged beyond the scale".to_owned()), "{facts:?}");
        }
        let far = find(
            find(&m, "maps").and_then(|m| if let V::Arr(a) = m { a.first() } else { None }).unwrap(),
            "not_judged",
        );
        assert_eq!(text_at(far.unwrap(), &["count"]).as_deref(), Some("105"));
        assert!(format!("{m:?}").contains("earlier processing unknown"));
        if let (Ok(to), true) = (std::env::var("FAR_PNG"), legend) {
            std::fs::write(to, of("image_digest")).unwrap();
        }
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// One point far above a sheet: said in the answer when the picture is framed to show everything, and not
/// when a saved view decides what is seen.
#[test]
fn the_answer_says_that_a_stray_point_makes_the_part_small() {
    let hint = "a few points far from all others make the rest small in the picture".to_owned();
    for (stray, said) in [(5., true), (0., false)] {
        let base = temp_dir("capture-stray");
        new_project(&base);
        std::fs::create_dir(base.join("in")).unwrap();
        corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
        corner(&base.join("in/scan.3mf"), 41, |x, y| if x + y == 0. { stray } else { 0. }, [0.; 3]);
        let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
        let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
        let hinted = |view: &str| notes(&base, &[("field", text(&field)), ("start_view", text(view))]).contains(&hint);
        assert_eq!((hinted("fit:top"), hinted("main")), (said, false), "{stray}");
        std::fs::remove_dir_all(base).unwrap();
    }
}
/// A viewport that hides the scan shows nothing of it, so nothing is said of its comparison either. A flight
/// has one scene: views that hide different elements are refused.
#[test]
fn a_picture_leaves_out_what_its_view_hides() {
    let base = temp_dir("capture-hidden");
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    corner(&base.join("in/scan.3mf"), 21, |_, _| 0.0002, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    let said = |what: &[(&str, V)]| notes(&base, what).contains(&"not aligned".to_owned());
    assert!(said(&[("start_view", text("main"))]));
    let only = obj(&[("viewport", text("main")), ("op", text("isolate")), ("entities", V::Arr(vec![text(&nominal)]))]);
    done(&base, "view.set_visibility@1", only);
    assert!(!said(&[("start_view", text("main"))]));
    // A `fit:` view shows everything, and a comparison that is asked for by name is shown anyway.
    assert!(said(&[]) && said(&[("start_view", text("main")), ("field", text(&field))]));
    let command = CommandId::parse(RENDER).unwrap();
    let views = V::Arr(vec![text("main"), text("fit:top")]);
    let params = obj(&[("views", views), ("frames_per_segment", n(3.)), ("width", n(320.)), ("height", n(240.))]);
    let reply = files_host(&base).into_port().call(&BusCall { command, params, dry_run: true });
    assert!(format!("{reply:?}").contains("the views hide different elements"), "{reply:?}");
    std::fs::remove_dir_all(base).unwrap();
}
/// A picture without anything to see is refused with the reason, for a view of the project as for a `fit:` view, and
/// nothing is stored. One test for each cause; all of them are known in a dry run.
#[test]
fn an_empty_picture_is_never_a_success() {
    let refused = |base: &Path, command: &str, params: V, why: &str| {
        for dry_run in [true, false] {
            let entries = journal_headers(&base.join("p")).len();
            let call = BusCall { command: CommandId::parse(command).unwrap(), params: params.clone(), dry_run };
            let said = format!("{:?}", files_host(base).into_port().call(&call));
            assert!(said.contains("nothing to show") && said.contains(why), "{why}: {said}");
            assert_eq!(journal_headers(&base.join("p")).len(), entries, "{why}");
        }
    };
    let shot = |more: &[(&str, V)]| {
        let mut all = picture(None, false);
        let V::Obj(p) = &mut all else { panic!() };
        p.extend(more.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
        all
    };
    let main = ("view", text("main"));
    let from_main = ("start_view", text("main"));
    // A project with a part and its comparison, moved by metres. The camera of `main` is at 2, -3, 2 and looks at 0.
    let project = |name: &str, moved: [f64; 3]| {
        let base = temp_dir(name);
        new_project(&base);
        std::fs::create_dir(base.join("in")).unwrap();
        corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., moved);
        corner(&base.join("in/scan.3mf"), 11, |_, _| 0.0002, moved);
        let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
        let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
        (base, [nominal, scan], ("field", text(&field)))
    };

    let base = temp_dir("capture-empty");
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    let nothing = "import a scan or a part";
    for view in [&main, &("view", text("fit:top"))] {
        refused(&base, SHOT, shot(std::slice::from_ref(view)), nothing);
    }
    refused(&base, RENDER, turntable(3., std::slice::from_ref(&from_main)), nothing);
    refused(&base, RENDER, turntable(3., &[]), nothing);
    std::fs::remove_dir_all(base).unwrap();

    let (base, _, field) = project("capture-empty-outside", [30., 0., 0.]);
    let outside = "outside of this view";
    refused(&base, SHOT, shot(std::slice::from_ref(&main)), outside);
    refused(&base, SHOT, shot(&[main.clone(), field.clone()]), outside);
    refused(&base, SHOT, shot(&[main.clone(), field.clone(), ("look", text("realistic"))]), outside);
    refused(&base, RENDER, turntable(3., &[from_main.clone(), field]), "nothing to show in frame 0: ");
    // A film that ends where nothing is.
    let views = V::Arr(vec![text("fit:top"), text("main")]);
    let film = [("views", views), ("frames_per_segment", n(3.)), ("width", n(320.)), ("height", n(240.))];
    refused(&base, RENDER, obj(&film), "nothing to show in frame ");
    std::fs::remove_dir_all(base).unwrap();

    let (base, _, field) = project("capture-empty-small", [-20., 30., -20.]);
    refused(&base, SHOT, shot(&[main.clone(), field]), "smaller than two pixels");
    std::fs::remove_dir_all(base).unwrap();

    // On the left of the picture, where the legend stands.
    let (base, _, field) = project("capture-empty-covered", [-1.66, -1.11, 0.]);
    let with_legend = |on| shot(&[main.clone(), field.clone(), ("overlays", obj(&[("legend", V::Bool(on))]))]);
    refused(&base, SHOT, with_legend(true), "the text covers all");
    std::fs::remove_dir_all(base).unwrap();

    let (base, both, _) = project("capture-empty-hidden", [0.; 3]);
    let fine =
        BusCall { command: CommandId::parse(SHOT).unwrap(), params: shot(std::slice::from_ref(&main)), dry_run: true };
    assert!(format!("{:?}", files_host(&base).into_port().call(&fine)).contains("DryRun"));
    let plane = [("viewport", text("main")), ("op", text("add")), ("shape", text("plane"))];
    let plane = [&plane[..], &[("point", text("1,0,0")), ("normal", text("1,0,0"))]].concat();
    done(&base, "view.set_clip@1", obj(&plane));
    refused(&base, SHOT, shot(std::slice::from_ref(&main)), "or cut away");
    done(&base, "view.set_clip@1", obj(&[("viewport", text("main")), ("op", text("clear"))]));
    let all = V::Arr(both.iter().map(|id| text(id)).collect());
    let hidden = "the view hides everything";
    let faint = obj(&[("viewport", text("main")), ("entities", all.clone()), ("opacity", text("0"))]);
    done(&base, "view.set_transparency@1", faint);
    refused(&base, SHOT, shot(std::slice::from_ref(&main)), hidden);
    let hide = obj(&[("viewport", text("main")), ("op", text("hide")), ("entities", all)]);
    done(&base, "view.set_visibility@1", hide);
    refused(&base, SHOT, shot(&[main]), hidden);
    refused(&base, RENDER, turntable(3., &[from_main]), hidden);
    std::fs::remove_dir_all(base).unwrap();
}
/// What is only seen from its edge has no pixel. That is known when it is drawn, and then nothing is stored. In a film
/// such a frame is said.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_flat_part_seen_from_its_edge_is_no_picture() {
    let base = temp_dir("capture-edge");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    sheet(&base.join("in/nominal.3mf"), 0.04);
    sheet(&base.join("in/scan.3mf"), 0.039);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    let shot = |view: &str, look: &str| {
        let mut all = picture(Some(&field), true);
        let V::Obj(p) = &mut all else { panic!() };
        p.extend([("view".to_owned(), text(view)), ("look".to_owned(), text(look))]);
        send(&mut files(&base), SHOT, all)
    };
    let entries = journal_headers(&dir).len();
    for look in ["measuring", "realistic"] {
        let said = format!("{:?}", shot("fit:front", look));
        assert!(said.contains("nothing to show: everything is seen from its edge"), "{said}");
    }
    assert_eq!(journal_headers(&dir).len(), entries);
    assert_eq!(shot("fit:top", "measuring").outcome, Outcome::Committed);
    // Half a turn about the x axis, from above: the second of these frames sees the edge.
    let turn = [("axis", text("0.02,0.02,0:1,0,0")), ("angle", text("360")), ("start_view", text("fit:top"))];
    let turn = [&turn[..], &[("field", text(&field))]].concat();
    let mut film = turntable(4., &turn);
    let e = send(&mut files(&base), RENDER, film.clone());
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let said = format!("{:?}", e.result);
    assert!(said.contains("2 of 4 frames show nothing, the first is frame 1"), "{said}");
    assert_eq!(manifest(&dir, &e)["empty_frames"], V::Arr(vec![n(1.), n(3.)]));
    // A part that is almost transparent can be seen, though a click goes through it.
    let faint = [("viewport", text("main")), ("entities", V::Arr(vec![text(&nominal), text(&scan)]))];
    done(&base, "view.set_transparency@1", obj(&[&faint[..], &[("opacity", text("0.05"))]].concat()));
    let mut all = picture(Some(&field), false);
    let V::Obj(p) = &mut all else { panic!() };
    p.insert("view".to_owned(), text("main"));
    let e = send(&mut files(&base), SHOT, all);
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let png = object(&dir, &text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap());
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut rgba).unwrap();
    let middle: std::collections::BTreeSet<_> =
        (150..210).flat_map(|y| (300..340).map(move |x| (y * 640 + x) * 4)).map(|i| rgba[i..i + 3].to_vec()).collect();
    assert!(middle.len() > 1, "the part is in the middle of the picture: {middle:?}");
    // A film that sees nothing else is refused.
    let V::Obj(p) = &mut film else { panic!() };
    p.extend([("axis".to_owned(), text("0.02,0.02,0:0,0,1")), ("start_view".to_owned(), text("fit:front"))]);
    let said = format!("{:?}", send(&mut files(&base), RENDER, film));
    assert!(said.contains("nothing to show: everything is seen from its edge"), "{said}");
    std::fs::remove_dir_all(base).unwrap();
}
/// A flat square with a corner at the origin.
fn sheet(path: &Path, side: f64) {
    let points: Vec<[f64; 3]> =
        (0..121).map(|i| [f64::from(i % 11) * side / 10., f64::from(i / 11) * side / 10., 0.]).collect();
    let cells = (0..10u64).flat_map(|j| (0..10u64).map(move |i| j * 11 + i));
    let faces: Vec<_> = cells.flat_map(|a| [[a, a + 1, a + 12], [a, a + 12, a + 11]]).collect();
    write_mesh(path, &points, &faces);
}
/// What the help shows as a first call of a picture command is one that this build accepts as it stands.
#[test]
fn the_example_pictures_can_be_made() {
    let base = temp_dir("capture-examples");
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    corner(&base.join("in/scan.3mf"), 21, |_, _| 0.0002, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    field_in(&base, (&scan, &nominal), "none", 0.001);
    let mut tried = 0;
    for def in fid_view_defs::capture::command_defs().unwrap() {
        let command = format!("{}@{}", def.id, def.major);
        if ![RENDER, SHOT].contains(&command.as_str()) {
            continue;
        }
        let Some(V::Arr(examples)) = find(&def.params_schema, "examples") else { panic!("{command}") };
        for params in examples {
            let call = BusCall { command: CommandId::parse(&command).unwrap(), params: params.clone(), dry_run: true };
            let reply = files_host(&base).into_port().call(&call);
            assert!(matches!(reply, ApiReply::DryRun { .. }), "{command}: {reply:?}");
            tried += 1;
        }
    }
    assert_eq!(tried, 2);
    std::fs::remove_dir_all(base).unwrap();
}
fn notes(base: &Path, what: &[(&str, V)]) -> Vec<String> {
    let mut shown = vec![("start_view", text("fit:top"))];
    shown.extend(what.iter().cloned());
    let command = CommandId::parse(RENDER).unwrap();
    let mut port = files_host(base).into_port();
    let reply = port.call(&BusCall { command, params: turntable(4., &shown), dry_run: true });
    let ApiReply::DryRun { result: V::Obj(result) } = reply else { panic!("{reply:?}") };
    let V::Arr(events) = &result["events"] else { panic!("{result:?}") };
    find(&events[0], "notes").map(words).unwrap()
}
fn find<'a>(v: &'a V, key: &str) -> Option<&'a V> {
    let V::Obj(o) = v else { return None };
    o.get(key).or_else(|| o.values().find_map(|v| find(v, key)))
}
fn words(v: &V) -> Vec<String> {
    let V::Arr(list) = v else { panic!("{v:?}") };
    list.iter().map(|v| text_at(v, &[]).unwrap()).collect()
}
/// The field after a quick alignment by four typed pairs.
fn rough_field(base: &Path, both: (&str, &str)) -> String {
    let pair = |p: [f64; 3]| {
        let at = |moved: [f64; 3]| V::Arr((0..3).map(|k| n(p[k] + moved[k])).collect());
        obj(&[("measured", at([0.0004, -0.0006, 0.0003])), ("reference", at([0.; 3]))])
    };
    let pairs = [[0.; 3], [0.04, 0., 0.], [0., 0.04, 0.], [0., 0., -0.01]].map(pair).to_vec();
    let quick = obj(&[("pairs", V::Arr(pairs)), ("preset", text("quick"))]);
    let quick = text_at(&done(base, "align.run_pick_pairs@1", quick), &["alignment"]).unwrap();
    field_in(base, both, &quick, 0.002).0
}

#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_doubtful_alignment_is_said_in_the_picture_and_the_manifest() {
    let base = temp_dir("capture-said");
    let dir = new_project(&base);
    let (nominal, scan, [(typed, _), (fine, _), _]) = compared(&base);
    let rough = rough_field(&base, (&scan, &nominal));
    let shot = |params: V| {
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let V::Obj(result) = e.result.unwrap() else { panic!() };
        let of = |key: &str| object(&dir, &text_at(&result[key], &[]).unwrap());
        let V::Obj(m) = fid_canon::parse(&of("manifest_digest")).unwrap() else { panic!() };
        let mut reader = png::Decoder::new(std::io::Cursor::new(of("image_digest"))).read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut rgba).unwrap();
        let yellow = rgba.chunks_exact(4).filter(|p| p[..3] == [0xFF, 0xD2, 0x4A]).count();
        let notes = words(&result["notes"]);
        assert_eq!(yellow > 40, !notes.is_empty(), "{yellow} pixels for {notes:?}");
        (notes, m)
    };
    for legend in [true, false] {
        for (field, warnings) in [(&fine, vec![]), (&rough, vec!["coarse_alignment", "alignment_without_inputs"])] {
            let (notes, m) = shot(picture(Some(field), legend));
            assert_eq!(notes.len(), warnings.len());
            let V::Obj(on) = &m["alignment"] else { panic!() };
            assert_eq!(
                (words(&on["warnings"]), &on["state"]),
                (warnings.iter().map(|w| w.to_string()).collect(), &text("current"))
            );
            assert_eq!(on["alignment"], text(&alignment_of(&base, field)));
            if legend {
                let V::Obj(shown) = &m["legend"] else { panic!() };
                assert_eq!(shown.get("notes").map(words).unwrap_or_default(), notes);
            }
        }
    }
    // Without a field, the picture has the colours that the viewport chose, on the scan where it was
    // measured. It says so, unless the alignment leaves the scan there.
    let (notes, m) = shot(picture(None, false));
    let V::Obj(on) = &m["alignments"] else { panic!() };
    assert_eq!(on.len(), 1);
    assert_eq!(notes.contains(&"shown where it was measured".to_owned()), !on.contains_key(&typed), "{notes:?}");
    std::fs::remove_dir_all(base).unwrap();
}

/// Whoever reads a value off the picture compares a colour on the part with a colour of the legend.
/// So on faces at any angle to the light, every band, the open ends and the points without data
/// have exactly the colour of their legend row. A shaded colour is a different one.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_part_has_exactly_the_colours_of_the_legend() {
    let base = temp_dir("capture-colours");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    // Six strips: one for each band, and one too far away to have a value.
    let strips = [-0.0008, -0.0003, 0., 0.0003, 0.0008, 0.0015];
    corner(&base.join("in/scan.3mf"), 25, |x, _| strips[((x / 0.04 * 6.) as usize).min(5)], [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    for view in ["top", "isometric"] {
        let mut params = picture(Some(&field), true);
        let V::Obj(p) = &mut params else { panic!() };
        p.insert("view".into(), text(&format!("fit:{view}")));
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{view}: {e:?}");
        let result = e.result.unwrap();
        let of = |key: &str| object(&dir, &text_at(&result, &[key]).unwrap());
        let V::Obj(m) = fid_canon::parse(&of("manifest_digest")).unwrap() else { panic!() };
        let V::Arr(rows) = m["legend"].clone().into_rows() else { panic!() };
        let mut colours: Vec<_> = rows.iter().map(|r| text_at(r, &["colour"]).unwrap()).collect();
        let V::Obj(shown) = &m["legend"] else { panic!() };
        // Both colours of the chequer.
        colours.extend(words(&shown["no_data_colours"]));
        let mut reader = png::Decoder::new(std::io::Cursor::new(of("image_digest"))).read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut rgba).unwrap();
        for hex in colours {
            let c = u32::from_str_radix(&hex[1..], 16).unwrap().to_be_bytes();
            // Right of the legend, so on the part.
            let on_part = rgba.chunks_exact(4).enumerate().filter(|(i, p)| i % 640 > 300 && p[..3] == c[1..]).count();
            assert!(on_part > 200, "{view}: {hex} covers {on_part} pixels of the part");
        }
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// `VIZ.RENDER.SHADE.REAL.PICT`: metal within the middle band, every other colour as in the key, and a picture and
/// a manifest that say so. Without a look, the picture is the one that it always was.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_realistic_look_keeps_the_colours_and_names_itself() {
    let base = temp_dir("capture-realistic");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    let strips = [-0.0008, -0.0003, 0., 0.0003, 0.0008, 0.0015];
    corner(&base.join("in/scan.3mf"), 25, |x, _| strips[((x / 0.04 * 6.) as usize).min(5)], [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    let shot = |more: &[(&str, V)]| {
        let mut params = picture(Some(&field), true);
        let V::Obj(p) = &mut params else { panic!() };
        p.extend(more.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let m = manifest(&dir, &e);
        let png = object(&dir, &text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap());
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut rgba).unwrap();
        // The colours of the part, right of the legend.
        let mut seen = BTreeMap::new();
        for (_, p) in rgba.chunks_exact(4).enumerate().filter(|(i, _)| i % 640 > 300) {
            *seen.entry(format!("#{:02x}{:02x}{:02x}", p[0], p[1], p[2])).or_insert(0) += 1;
        }
        (m, seen, rgba)
    };
    let real = ("look", text("realistic"));
    let (plain, _, first) = shot(&[]);
    let (named, _, again) = shot(&[("look", text("measuring"))]);
    assert!(first == again && !plain.contains_key("look") && !named.contains_key("look"));
    let (m, seen, _) = shot(std::slice::from_ref(&real));
    let (_, all, _) = shot(&[real.clone(), ("all_colours", V::Bool(true))]);
    let V::Arr(rows) = m["legend"].clone().into_rows() else { panic!() };
    for row in &rows {
        let colour = text_at(row, &["colour"]).unwrap();
        let is_metal = text_at(row, &["shown_as"]).is_some();
        let count = |seen: &BTreeMap<String, i32>| seen.get(&colour).copied().unwrap_or(0);
        assert!(count(&all) > 200, "{colour}: {}", count(&all));
        assert_eq!(count(&seen) > 200, !is_metal, "{colour}: {}", count(&seen));
    }
    assert_eq!(rows.iter().filter(|r| text_at(r, &["shown_as"]).is_some()).count(), 1);
    // The chequer of what has no value stays.
    assert!(["#000000", "#606060"].iter().all(|c| seen.get(*c).is_some_and(|n| *n > 200)), "{seen:?}");
    assert_eq!((&m["look"], &m["light_level"]), (&text("realistic"), &text("low")));
    let V::Obj(material) = &m["material"] else { panic!() };
    assert_eq!(material["measured"], V::Bool(false));
    assert!(matches!(m["light_directions"], V::Num(x) if x >= 64.));
    let V::Obj(legend) = &m["legend"] else { panic!() };
    let said = words(&legend["remarks"]);
    let has = |what: &str| said.iter().any(|w| w.contains(what));
    assert!(has("shown as metal") && has("Realistic view") && has("not lit"), "{said:?}");

    assert!(has("darker in hollows") && !has("below the part"), "{said:?}");
    // The shadow is said where it is, and only there.
    for (view, there) in [("fit:isometric", true), ("fit:bottom", false)] {
        let (m, ..) = shot(&[real.clone(), ("contact_shadow", V::Bool(true)), ("view", text(view))]);
        let V::Obj(legend) = &m["legend"] else { panic!() };
        assert_eq!(words(&legend["remarks"]).iter().any(|w| w.contains("below the part")), there, "{view}");
        let bytes = fid_canon::to_canonical_bytes(&m["legend"]).unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        assert_eq!(m["legend_digest"], text(digest.as_str()));
    }

    // A film: each frame is the same bytes again, and its manifest says the look.
    let film = || {
        let e = send(&mut files(&base), RENDER, turntable(8., &[real.clone(), ("field", text(&field))]));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        manifest(&dir, &e)
    };
    let (one, two) = (film(), film());
    assert_eq!((&one["frames"], &one["look"]), (&two["frames"], &text("realistic")));
    std::fs::remove_dir_all(base).unwrap();
}

/// `VIZ.RENDER.SHADE.MESH`: a scan of one side, seen from behind, has no colour of the comparison, and the key says how
/// a back is drawn. Seen from the front, nothing is said.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_back_of_a_compared_surface_has_no_colour_of_the_legend() {
    let base = temp_dir("capture-back");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    // The top is nowhere below the edges of the walls, so that no back stands out.
    let strips = [0., 0.0001, 0.0002, 0.0003, 0.0008, 0.0015];
    corner(&base.join("in/scan.3mf"), 25, |x, _| strips[((x / 0.04 * 6.) as usize).min(5)], [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    for look in ["measuring", "realistic"] {
        for (view, back) in [("fit:bottom", true), ("fit:top", false)] {
            let mut params = picture(Some(&field), true);
            let V::Obj(p) = &mut params else { panic!() };
            p.extend([("view".to_owned(), text(view)), ("look".to_owned(), text(look))]);
            let e = send(&mut files(&base), SHOT, params);
            assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
            let m = manifest(&dir, &e);
            let V::Obj(legend) = &m["legend"] else { panic!() };
            let said = legend.get("remarks").map(words).unwrap_or_default();
            assert_eq!(said.iter().any(|w| w.contains("back of a surface")), back, "{look} {view}: {said:?}");
            let png = object(&dir, &text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap());
            let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
            let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
            reader.next_frame(&mut rgba).unwrap();
            // Right of the legend, so on the part.
            let part = || rgba.chunks_exact(4).enumerate().filter(|(i, _)| i % 640 > 300).map(|(_, p)| p);
            let coloured = part().filter(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) > 24).count();
            assert_eq!(coloured > 200, !back, "{look} {view}: {coloured} pixels have a colour");
            let first = &rgba[640 * 4 - 4..640 * 4 - 1];
            assert!(part().filter(|p| &p[..3] != first).count() > 5000, "{look} {view}: the part is there");
        }
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// The shadow below the part: where nobody chooses, a part alone has one and a comparison has none (the test above).
/// A choice always counts, and the picture says the shadow whenever it has one. The measuring look never has it.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_part_alone_has_a_shadow_unless_it_is_chosen_away() {
    let base = temp_dir("capture-shadow");
    let dir = new_project(&base);
    let shot = |look: &str, chosen: Option<bool>| {
        let mut p = shot("fit:isometric", 640., 480.);
        let V::Obj(o) = &mut p else { panic!() };
        o.insert("look".into(), text(look));
        o.extend(chosen.map(|c| ("contact_shadow".to_owned(), V::Bool(c))));
        let e = send(&mut session(&base, None), SHOT, p);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let m = manifest(&dir, &e);
        let says = m.get("facts").is_some_and(|f| words(f).iter().any(|w| w.contains("below the part")));
        (says, text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap())
    };
    let [silent, on, off] = [None, Some(true), Some(false)].map(|c| shot("realistic", c));
    assert_eq!((silent.0, on.0, off.0), (true, true, false));
    assert!(silent.1 == on.1 && on.1 != off.1);
    assert!(!shot("measuring", None).0);
    // A film of the same part.
    let film = |more: &[(&str, V)]| {
        let more = [&[("look", text("realistic"))], more].concat();
        let e = send(&mut session(&base, None), RENDER, turntable(2., &more));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        manifest(&dir, &e)["frames"].clone()
    };
    let (silent, on, off) =
        (film(&[]), film(&[("contact_shadow", V::Bool(true))]), film(&[("contact_shadow", V::Bool(false))]));
    assert!(silent == on && on != off);
    std::fs::remove_dir_all(base).unwrap();
}

/// What cannot be is refused before anything is drawn.
#[test]
fn a_realistic_picture_has_to_have_room_for_its_words() {
    let base = temp_dir("capture-realistic-room");
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    corner(&base.join("in/scan.3mf"), 21, |_, _| 0.0002, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    let ask = |more: &[(&str, V)]| {
        let mut params = picture(Some(&field), false);
        let V::Obj(p) = &mut params else { panic!() };
        p.extend(more.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
        let call = BusCall { command: CommandId::parse(SHOT).unwrap(), params, dry_run: true };
        format!("{:?}", files_host(&base).into_port().call(&call))
    };
    let real = ("look", text("realistic"));
    assert!(ask(std::slice::from_ref(&real)).contains("DryRun"));
    let small = [("width", n(64.)), ("height", n(64.))];
    let refused = ask(&[&small[..], std::slice::from_ref(&real)].concat());
    assert!(refused.contains("make it larger"), "{refused}");
    assert!(ask(&[("all_colours", V::Bool(true))]).contains("look realistic"));
    assert!(ask(&[("look", text("shiny"))]).contains("Failed"));
    std::fs::remove_dir_all(base).unwrap();
}

/// `PICT` AC-7: what the realistic look cannot draw is refused with the reason. A picture in the other look with
/// the words and the key of this one would mislead.
#[test]
fn a_transparent_part_has_no_realistic_picture() {
    let base = temp_dir("capture-realistic-transparent");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    corner(&base.join("in/scan.3mf"), 21, |_, _| 0.0002, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.001).0;
    let faint = obj(&[("viewport", text("main")), ("entities", V::Arr(vec![text(&scan)])), ("opacity", text("0.5"))]);
    let e = send(&mut files(&base), "view.set_transparency@1", faint);
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let entries = journal_headers(&dir).len();
    let real = ("look", text("realistic"));
    let mut shot = picture(None, false);
    let V::Obj(p) = &mut shot else { panic!() };
    p.extend([("view".to_owned(), text("main")), ("look".to_owned(), text("realistic"))]);
    for (command, params) in [
        (SHOT, shot),
        (RENDER, turntable(3., &[real.clone(), ("start_view", text("main"))])),
        (RENDER, turntable(3., &[real, ("start_view", text("main")), ("field", text(&field))])),
    ] {
        let refused = send(&mut files(&base), command, params);
        let said = format!("{refused:?}");
        assert!(refused.outcome == Outcome::Failed && said.contains("a part is transparent"), "{said}");
        assert!(said.contains("use the measuring look"), "{said}");
    }
    // One such view in a film is enough, and it is known before anything is drawn.
    let views = V::Arr(vec![text("fit:isometric"), text("main")]);
    let film = [("views", views), ("frames_per_segment", n(3.)), ("width", n(320.)), ("height", n(240.))];
    let film = obj(&[&film[..], &[("look", text("realistic"))]].concat());
    let mut shot = picture(None, false);
    let V::Obj(p) = &mut shot else { panic!() };
    p.extend([("view".to_owned(), text("main")), ("look".to_owned(), text("realistic"))]);
    for (command, params) in [(SHOT, shot), (RENDER, film)] {
        let call = BusCall { command: CommandId::parse(command).unwrap(), params, dry_run: true };
        let said = format!("{:?}", files_host(&base).into_port().call(&call));
        assert!(said.contains("a part is transparent"), "{said}");
    }
    assert_eq!(journal_headers(&dir).len(), entries, "nothing is journalled");
    std::fs::remove_dir_all(base).unwrap();
}

/// How a published sequence can be made again by a build without a video encoder. There is no replay
/// command yet, so this runs the recorded commands: in the same project, with the parameters that the
/// journal has, every frame and the manifest are the same bytes. In a new project the software draws new
/// IDs, which the manifest names, and the frames are the same bytes again.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_recorded_sequence_is_made_again_without_an_encoder() {
    let images = |m: &std::collections::BTreeMap<String, V>| -> Vec<String> {
        let V::Arr(f) = &m["frames"] else { panic!() };
        f.iter().map(|f| text_at(f, &["image"]).unwrap()).collect()
    };
    let made = [0, 1].map(|i| {
        let base = temp_dir(&format!("capture-again-{i}"));
        let dir = new_project(&base);
        let (_, _, [_, (field, _), _]) = compared(&base);
        let draw = |legend: bool| {
            let shown = [("field", text(&field)), ("legend", V::Bool(legend)), ("start_view", text("fit:top"))];
            let e = send(&mut files(&base), RENDER, turntable(2., &shown));
            assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
            manifest(&dir, &e)
        };
        let (plain, with_legend) = (draw(false), draw(true));
        // The parameters as the journal has them, by a host that has no encoder.
        let mut args = vec![];
        let store = Store::open(&dir, OpenMode::Read).unwrap();
        fid_journal::Journal::visit_verified_store(&store, "record", |e| {
            if matches!(&e.header().body, fid_journal::HeaderBody::Command(c) if c.id == "capture.render_animation") {
                args.push(e.payload().values[&fid_journal::Field::Args].clone());
            }
            Ok::<(), ()>(())
        })
        .unwrap()
        .unwrap();
        drop(store);
        assert_eq!(args.len(), 2);
        assert!(args.iter().all(|a| matches!(a, V::Obj(a) if !a.contains_key("video_fps"))));
        let again = send(&mut files(&base), RENDER, args.remove(1));
        assert_eq!(manifest(&dir, &again), with_legend);
        std::fs::remove_dir_all(base).unwrap();
        (images(&plain), images(&with_legend), with_legend["legend"].clone().into_rows())
    });
    let [(plain, legend, rows), (plain_2, legend_2, rows_2)] = made;
    assert_eq!((plain, rows), (plain_2, rows_2), "the same geometry, colours and counts");
    assert_eq!(legend, legend_2, "nothing in the picture depends on the IDs of the project");
}

trait Rows {
    fn into_rows(self) -> V;
}
impl Rows for V {
    fn into_rows(self) -> V {
        let V::Obj(mut o) = self else { panic!() };
        o.remove("rows").unwrap()
    }
}

/// `VIZ.OVERLAY.LABEL.LAYOUT` and `.MODEL` in a project: every label of a comparison gets a stored place, twice the same.
/// A label that a person puts somewhere stays there and the others make room, for that camera and size and no other.
/// Returns the folder, the project and the comparison, with one label put in place for 640 by 480 and one pinned there, and
/// the first of them and the place at the comparison that a label shows.
fn placed_by_hand(name: &str) -> (std::path::PathBuf, std::path::PathBuf, String, [String; 2]) {
    let base = temp_dir(name);
    let dir = new_project(&base);
    let (_, _, [_, (field, _), _]) = compared(&base);
    let search = obj(&[("field", text(&field)), ("count", n(3.)), ("separation", n(0.008))]);
    let found = done(&base, "compare.extreme_search@1", search);
    let V::Arr(outputs) = find(&found, "outputs").unwrap() else { panic!() };
    let extremes = text_at(&outputs[0], &["element"]).unwrap();
    let made = done(&base, "compare.point_add_labels_extremes@1", obj(&[("extremes", text(&extremes))]));
    let V::Arr(made) = find(&made, "outputs").unwrap() else { panic!() };
    let source = text_at(&made[0], &["element"]).unwrap();
    let command = format!(
        "view layout-labels --field {field} --view fit:isometric --width 640 --height 480 --project root:work/p --json"
    );
    let lay_out = || {
        let e = line(files_closed(&base), &command);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        e.result.unwrap()
    };
    let list = |v: &V, key: &str| words(find(v, key).unwrap());
    let first = lay_out();
    let added = list(&first, "added");
    assert!((4..=6).contains(&added.len()) && list(&first, "hidden").is_empty(), "{first:?}");
    assert_eq!((find(&first, "moved"), find(&first, "placed")), (Some(&n(0.)), Some(&n(added.len() as f64))));
    let again = lay_out();
    assert!(list(&again, "added").is_empty());
    assert_eq!(find(&again, "label_set_digest"), find(&first, "label_set_digest"));

    // The edge of the picture is no place that the layout takes.
    let label = &added[0];
    let edit =
        format!("view edit-label --label {label} --view fit:isometric --at 0.62 --at 0.01 --width 640 --height 480");
    let e = line(files_closed(&base), &format!("{edit} --project root:work/p --json"));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let moved = lay_out();
    assert_eq!((find(&moved, "moved"), find(&moved, "placed")), (Some(&n(1.)), Some(&n(added.len() as f64 - 1.))));
    // In no other size and under no other view is it where the person put it.
    for other in ["--view fit:isometric --width 641 --height 480", "--view fit:top --width 640 --height 480"] {
        let e = line(
            files_closed(&base),
            &format!("view layout-labels --field {field} {other} --project root:work/p --json"),
        );
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let result = e.result.unwrap();
        assert_eq!(find(&result, "moved"), Some(&n(0.)), "{other}");
        let elsewhere: &[String] = if other.contains("isometric") { &added[..1] } else { &[] };
        assert_eq!(list(&result, "elsewhere"), elsewhere, "{other}");
    }
    // The layouts since then have not touched it.
    let after = lay_out();
    assert_eq!(find(&after, "moved"), Some(&n(1.)));
    // Another one is pinned where it stands. It stays there too, and nothing else moves.
    let pin = format!("view edit-label --label {} --view fit:isometric --pinned true", added[1]);
    let e = line(files_closed(&base), &format!("{pin} --project root:work/p --json"));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let pinned = lay_out();
    assert_eq!((find(&pinned, "moved"), list(&pinned, "elsewhere").len()), (Some(&n(2.)), 0));
    assert_eq!(find(&pinned, "label_set_digest"), find(e.result.as_ref().unwrap(), "label_set_digest"));
    (base, dir, field, [label.clone(), source])
}

#[test]
fn a_label_that_a_person_moved_stays_and_the_others_make_room() {
    let (base, dir, field, [label, source]) = placed_by_hand("labels-by-hand");
    let before = journal_headers(&dir).len();
    let refused = |command: &str, why: &str| {
        let e = line(files_closed(&base), &format!("{command} --project root:work/p --json"));
        assert_eq!(e.outcome, Outcome::Failed, "{command}: {e:?}");
        assert!(format!("{e:?}").contains(why), "{command}: {e:?}");
    };
    refused(&format!("view add-label --source {field} --template deviation"), "NotLabelable");
    refused(&format!("view add-label --source {label} --template deviation"), "NotLabelable");
    refused(&format!("view add-label --source {source} --template name,deviation"), "AlreadyLabelled");
    refused(&format!("view edit-label --label {field} --view main --at 0.5 --at 0.5"), "UnknownLabel");
    refused(&format!("view edit-label --label {label} --view fit:top --at 0.5 --at 0.5"), "no size of its own");
    refused(&format!("view edit-label --label {label} --view main --width 640 --height 480"), "belong to at");
    refused(&format!("view layout-labels --field {field} --view nowhere --width 640 --height 480"), "UnknownView");
    assert_eq!(journal_headers(&dir).len(), before);
    // In a viewport the size is that of the view.
    let run = |command: &str| {
        let e = line(files_closed(&base), &format!("{command} --project root:work/p --json"));
        assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
        e.result.unwrap()
    };
    let digest = |v: &V| find(v, "label_set_digest").cloned();
    // A saved view is the same one by its name and by its ID, and after it got another name.
    let saved = run("view save-view --viewport main --name Front");
    let id = text_at(&saved, &["view_id"]).unwrap();
    run(&format!("view edit-label --label {label} --view Front --at 0.5 --at 0.25 --width 640 --height 480"));
    let moved = |view: &str| {
        let result = run(&format!("view layout-labels --field {field} --view {view} --width 640 --height 480"));
        find(&result, "moved").cloned()
    };
    assert_eq!((moved("Front"), moved(&id)), (Some(n(1.)), Some(n(1.))));
    run(&format!("view rename-view --view-id {id} --name Side"));
    assert_eq!(moved("Side"), Some(n(1.)));
    // `fit:best` finds the same corner for the layout as for the picture.
    run(&format!("view edit-label --label {label} --view fit:best --at 0.5 --at 0.25 --width 640 --height 480"));
    assert_eq!(moved("fit:best"), Some(n(1.)));
    let there = run(&format!("view edit-label --label {label} --view main --at 0.5 --at 0.25"));
    let named = run(&format!("view edit-label --label {label} --template name,deviation"));
    assert_ne!(digest(&there), digest(&named));
    let gone = run(&format!("view remove-label --label {label}"));
    assert_ne!(digest(&named), digest(&gone));
    refused(&format!("view remove-label --label {label}"), "UnknownLabel");
    std::fs::remove_dir_all(base).unwrap();
}

/// The picture has the labels where the layout and the person put them.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_picture_has_the_labels_where_they_were_put() {
    let (base, dir, field, _) = placed_by_hand("labels-by-hand-drawn");
    let shot = |width: f64| {
        let overlays = obj(&[("legend", V::Bool(true)), ("labels", V::Bool(true))]);
        let params = obj(&[
            ("view", text("fit:isometric")),
            ("width", n(width)),
            ("height", n(480.)),
            ("field", text(&field)),
            ("overlays", overlays),
        ]);
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        if let Ok(to) = std::env::var("MOVED_PNG") {
            let png = object(&dir, &text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap());
            std::fs::write(format!("{to}-{width}.png"), png).unwrap();
        }
        let m = manifest(&dir, &e);
        let V::Arr(labels) = &m["labels"] else { panic!() };
        let by_hand = labels.iter().filter(|l| text_at(l, &["placed_by"]).as_deref() == Some("person")).count();
        assert!(labels.iter().all(|l| find(l, "shown") == Some(&V::Bool(true))), "{labels:?}");
        (by_hand, format!("{:?}", m.get("hints")))
    };
    assert_eq!(shot(640.), (2, "None".to_owned()));
    let (by_hand, hints) = shot(800.);
    assert!(by_hand == 0 && hints.contains("another camera or size"), "{hints}");
    std::fs::remove_dir_all(base).unwrap();
}

/// `overlays.labels`: the labels of the extremes stand beside the part with the values of the field, each with
/// its line, and the manifest says what they say. Those of another field are not in the picture.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_screenshot_has_the_labels_of_its_field() {
    let base = temp_dir("capture-labels");
    let dir = new_project(&base);
    let (_, _, [(before, _), (field, _), _]) = compared(&base);
    let labelled = |field: &str, count: f64| {
        let search = obj(&[("field", text(field)), ("count", n(count)), ("separation", n(0.008))]);
        let found = done(&base, "compare.extreme_search@1", search);
        let V::Arr(outputs) = find(&found, "outputs").unwrap() else { panic!() };
        let extremes = text_at(&outputs[0], &["element"]).unwrap();
        done(&base, "compare.point_add_labels_extremes@1", obj(&[("extremes", text(&extremes))]));
    };
    labelled(&before, 1.);
    let shot_from = |field: &str, labels: bool, view: &str| {
        let overlays = obj(&[("legend", V::Bool(true)), ("labels", V::Bool(labels))]);
        let params = obj(&[
            ("view", text(view)),
            ("width", n(1600.)),
            ("height", n(900.)),
            ("field", text(field)),
            ("overlays", overlays),
        ]);
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let result = e.result.unwrap();
        let of = |k: &str| object(&dir, &text_at(&result, &[k]).unwrap());
        let V::Obj(m) = fid_canon::parse(&of("manifest_digest")).unwrap() else { panic!() };
        (of("image_digest"), m, words(find(&result, "notes").unwrap()))
    };
    let shot = |field: &str, labels: bool| shot_from(field, labels, "fit:isometric");
    // This field has none, and the picture says so.
    assert!(shot(&field, true).2.contains(&"no labels on this field".to_owned()));
    labelled(&field, 3.);
    let (picture, m, notes) = shot(&field, true);
    assert!(notes.iter().all(|n| !n.contains("label")), "{notes:?}");
    let V::Arr(labels) = &m["labels"] else { panic!() };
    assert!((4..=6).contains(&labels.len()), "{}", labels.len());
    for l in labels {
        assert_eq!(find(l, "shown"), Some(&V::Bool(true)));
        assert_eq!(find(l, "state"), Some(&V::Null), "nobody decided");
        assert_eq!(text_at(l, &["source_digest"]), text_at(&V::Obj(m.clone()), &["field_digest"]));
        let V::Arr(lines) = find(l, "lines").unwrap() else { panic!() };
        assert_eq!((lines.len(), text_at(&lines[0], &["provenance"]).as_deref()), (1, Some("computed")));
    }
    let largest = |l: &V| {
        let V::Arr(lines) = find(l, "lines").unwrap() else { panic!() };
        words(find(&lines[0], "numbers").unwrap())[0].clone()
    };
    let shown: Vec<_> = labels.iter().map(largest).collect();
    let V::Obj(legend) = &m["legend"] else { panic!() };
    let Some(V::Num(metres)) = find(&legend["facts"], "largest_deviation_m") else { panic!() };
    // With its sign, as at the label.
    let wanted = format!("{:+.4}", metres * 1000.);
    assert!(shown.contains(&wanted), "{shown:?} {wanted}");
    assert_ne!(picture, shot(&field, false).0);
    let counts = |m: &BTreeMap<String, V>| ["all", "covered", "hidden"].map(|k| find(&m["label_counts"], k).cloned());
    assert_eq!(counts(&m), [labels.len() as f64, 0., 0.].map(|n| Some(V::Num(n))));
    // The scan is of the outside only, so its walls are seen from behind.
    let back = "Grey with slanted lines: back of a surface";
    assert_eq!(words(find(&m["legend"], "remarks").unwrap()), [back]);
    // From the front the points lie behind a wall of the part: said at the label and in the legend.
    let (behind, m, _) = shot_from(&field, true, "fit:front");
    let said = words(find(&m["legend"], "remarks").unwrap());
    assert_eq!(said.iter().filter(|w| *w != back).collect::<Vec<_>>(), ["Open mark: point behind the surface"]);
    if let Ok(to) = std::env::var("BEHIND_PNG") {
        std::fs::write(to, behind).unwrap();
    }
    if let Ok(to) = std::env::var("LABELS_PNG") {
        std::fs::write(to, picture).unwrap();
    }
    // Labels belong to a comparison.
    let without = obj(&[("overlays", obj(&[("labels", V::Bool(true))])), ("width", n(640.)), ("height", n(360.))]);
    let e = send(&mut files(&base), SHOT, without);
    assert!(format!("{e:?}").contains("labels need field"), "{e:?}");
    std::fs::remove_dir_all(base).unwrap();
}

/// Of several comparisons of one element the one whose colours were set last is shown, as in the window. A
/// picture without a legend states the unit of that one, and its manifest has the same words.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_map_that_was_set_last_is_the_one_that_is_shown() {
    let base = temp_dir("capture-last");
    let dir = new_project(&base);
    let (_, _, fields) = compared(&base);
    // The first one again after the second: what counts is the order of the commands, not of the elements.
    for (i, unit) in [(0, "um"), (1, "mm"), (0, "um"), (2, "mm")] {
        let spec = obj(&[
            ("mode", text("stepped")),
            ("edges_m", V::Arr(["-0.0005", "-0.0001", "0.0001", "0.0005"].map(text).to_vec())),
            ("display_unit", text(unit)),
            ("palette", obj(&[("id", text("pal.step.cvd")), ("version", n(1.))])),
            ("out_of_range", text("clamp_hatch")),
        ]);
        done(&base, "view.set_colormap@1", obj(&[("field", text(&fields[i].0)), ("spec", spec)]));
        let e = send(&mut files(&base), SHOT, picture(None, false));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let m = fid_canon::parse(&object(&dir, &text_at(&e.result.unwrap(), &["manifest_digest"]).unwrap())).unwrap();
        let facts = words(find(&m, "facts").unwrap());
        // The counts and the largest value are those of this comparison alone, and so are the colours.
        let e = send(&mut files(&base), SHOT, picture(Some(&fields[i].0), false));
        let alone = e.result.unwrap();
        let alone = fid_canon::parse(&object(&dir, &text_at(&alone, &["manifest_digest"]).unwrap())).unwrap();
        assert_eq!(facts, words(find(&alone, "facts").unwrap()), "{i}");
        // The manifest has the bands, the colours, the palette and the unit without a legend too.
        let map = |m: &V| if let Some(V::Arr(maps)) = find(m, "maps") { maps.clone() } else { panic!() };
        assert_eq!(map(&m), map(&alone), "{i}");
        assert_eq!(text_at(&map(&m)[0], &["field"]).as_ref(), Some(&fields[i].0));
        assert_eq!(text_at(&map(&m)[0], &["colormap", "display_unit"]).as_deref(), Some(unit));
        let Some(V::Arr(bands)) = find(&map(&m)[0], "bands").cloned() else { panic!() };
        assert_eq!((bands.len(), find(&bands[0], "to_m")), (5, Some(&V::Num(-0.0005))));
        let doubts = words(find(&m, "notes").unwrap());
        assert_eq!(doubts.contains(&"shown where it was measured".to_owned()), i != 0, "{i}: {doubts:?}");
        let largest = facts.iter().find(|l| l.contains("argest")).unwrap_or_else(|| panic!("{facts:?}"));
        assert!(largest.contains(&format!(" {unit}")), "{i}: {facts:?}");
        assert_eq!(find(&m, "alignments").map(|a| format!("{a:?}").contains(&fields[i].0)), Some(true), "{i}: {m:?}");
    }
    std::fs::remove_dir_all(base).unwrap();
}

// ------------------------------------------------------------------ the picture of a comparison in a report

/// All six sides of a 40 by 40 by 10 mm block, each with `side * side` points. The top is moved up by `top` metres at
/// each of them and the underside down by `under`.
fn block(path: &Path, side: usize, top: impl Fn(f64, f64) -> f64, under: impl Fn(f64, f64) -> f64) {
    let mut points: Vec<[f64; 3]> = vec![];
    let mut faces = vec![];
    let mut patch = |at: &dyn Fn(f64, f64) -> [f64; 3]| {
        let first = points.len();
        for j in 0..side {
            points.extend((0..side).map(|i| at(i as f64 / (side - 1) as f64, j as f64 / (side - 1) as f64)));
        }
        for j in 0..side - 1 {
            for i in 0..side - 1 {
                let a = (first + j * side + i) as u64;
                let up = a + side as u64;
                faces.extend([[a, a + 1, up + 1], [a, up + 1, up]]);
            }
        }
    };
    const W: f64 = 0.04;
    const H: f64 = 0.01;
    patch(&|u, v| [W * u, W * v, top(W * u, W * v)]);
    patch(&|u, v| [W * v, W * u, -H - under(W * v, W * u)]);
    patch(&|u, v| [W * u, 0., H * (v - 1.)]);
    patch(&|u, v| [W * v, W, H * (u - 1.)]);
    patch(&|u, v| [0., W * v, H * (u - 1.)]);
    patch(&|u, v| [W, W * u, H * (v - 1.)]);
    write_mesh(path, &points, &faces);
}

/// A block whose scan has a dent of 0.1 mm on the top and a bump of 0.2 mm in the middle of the underside, compared
/// with the one without them, and a report. The project has no colour map. Gives the report and the comparison.
fn bumpy_report(base: &Path, side: usize) -> (String, String) {
    for folder in ["in", "out"] {
        std::fs::create_dir(base.join(folder)).unwrap();
    }
    let near = |x: f64, y: f64, at: f64| (x - at).abs() < 0.003 && (y - at).abs() < 0.003;
    block(&base.join("in/nominal.3mf"), 5, |_, _| 0., |_, _| 0.);
    let dent = |x, y| if near(x, y, 0.03) { -0.0001 } else { 0. };
    block(&base.join("in/scan.3mf"), side, dent, |x, y| if near(x, y, 0.02) { 0.0002 } else { 0. });
    let nominal = import(base, "nominal.3mf");
    let scan = import(base, "scan.3mf");
    report_of(base, &scan, &nominal)
}

/// Compares `scan` with `nominal` as they lie and makes a report. Gives the report and the comparison.
fn report_of(base: &Path, scan: &str, nominal: &str) -> (String, String) {
    let unit = V::Arr((0..16).map(|i| text(if i % 5 == 0 { "1" } else { "0" })).collect());
    let as_it_lies = obj(&[
        ("form", text("matrix4")),
        ("order", text("row_major")),
        ("direction", text("data_to_reference")),
        ("matrix", unit),
        ("length_unit", text("mm")),
    ]);
    let alignment = text_at(&done(base, "align.set_matrix@1", as_it_lies), &["alignment"]).unwrap();
    let compare = [
        ("actual", text(scan)),
        ("nominal", text(nominal)),
        ("alignment", text(&alignment)),
        ("method", text("shortest")),
        ("max_distance", n(0.002)),
        ("max_angle", n(1.)),
    ];
    let compared = done(base, "compare.surface_cad@1", obj(&compare));
    let report = [("template", text("tmpl:char-table")), ("title", text("Block"))];
    let report = text_at(&done(base, "report.apply_template@1", obj(&report)), &["report_id"]).unwrap();
    (report, first_output(&compared))
}

fn first_output(result: &V) -> String {
    let V::Obj(o) = result else { panic!() };
    let V::Arr(outputs) = &o["outputs"] else { panic!() };
    text_at(&outputs[0], &["element"]).unwrap()
}

/// Exports `report` as `name` with the command `report.export_<what>@1` in a session that `policy` holds for.
fn export_under(base: &Path, policy: Option<Policy>, report: &str, what: &str, name: &str, more: &[(&str, V)]) -> V {
    let called = if what == "csv" { "base" } else { "name" };
    let mut params = vec![("resolved", text(report)), ("root", text("root:out")), (called, text(name))];
    params.extend(more.iter().cloned());
    let mut session = tracker(files_under(base, policy).into_transport());
    let e = send(&mut session, &format!("report.export_{what}@1"), obj(&params));
    assert_eq!(e.outcome, Outcome::Committed, "{what}: {e:?}");
    e.result.unwrap()
}

/// The pictures in an HTML file.
fn images_of(html: &str) -> Vec<Vec<u8>> {
    use base64::Engine as _;
    let sources = html.split("src=\"data:image/png;base64,").skip(1).map(|rest| rest.split_once('"').unwrap().0);
    sources.map(|data| base64::engine::general_purpose::STANDARD.decode(data).unwrap()).collect()
}

/// The data of the image in a PNG file, which a PDF has as it is.
fn image_data(png: &[u8]) -> Vec<u8> {
    let mut at = 8;
    let mut data = vec![];
    while let Some(head) = png.get(at..at + 8) {
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        if &head[4..] == b"IDAT" {
            data.extend_from_slice(&png[at + 8..at + 8 + len]);
        }
        at += 12 + len;
    }
    data
}
fn holds(file: &[u8], part: &[u8]) -> bool {
    file.windows(part.len()).any(|w| w == part)
}

/// `RPT.MODEL.BLOCKS.CMPVIEW` AC-1 and AC-3 to AC-6: a report shows both sides of the part, since the largest deviation
/// is on the underside. Every format has the same bytes, which the project keeps, and a lost one never stops an export.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_report_has_pictures_of_its_comparison() {
    let base = temp_dir("report-pictures");
    let dir = new_project(&base);
    let (report, field) = bumpy_report(&base, 21);
    let export = |of: &str, what: &str, name: &str| export_under(&base, None, of, what, name, &[]);
    let read = |name: &str| std::fs::read(base.join("out").join(name)).unwrap();

    let first = export(&report, "html", "a.html");
    let html = String::from_utf8(read("a.html")).unwrap();
    let images = images_of(&html);
    assert_eq!(images.len(), 2);
    let digests: Vec<String> =
        images.iter().map(|i| Digest::from_bytes(fid_canon::digest_bytes(i).0).as_str().to_owned()).collect();
    for (image, digest) in images.iter().zip(&digests) {
        assert_eq!(&object(&dir, digest), image);
        assert_eq!(image[16..24], [1400_u32.to_be_bytes(), 950_u32.to_be_bytes()].concat());
    }
    for said in [
        "Isometric view, seen from +x, +y and -z. A is the highest deviation, B the lowest one.",
        "This report chose the scale of the colours from the deviations. It is no tolerance: no colour says whether the part is good.",
        "Printed in black and white, the colours above and below zero can look alike.",
        "B is on the far side; the next picture shows it from another side.",
        "The same seen from -x, -y and +z, to show B.",
        "Highest deviation (A in the picture)",
        "Lowest deviation (B in the picture)",
    ] {
        assert!(html.contains(said), "{said}: {html}");
    }
    let places = [html.find("<figure"), html.find("Highest deviation (A")];
    assert!(places[0] < places[1], "{places:?}");

    // The other formats have the bytes of the first export.
    export(&report, "pdf", "a.pdf");
    export(&report, "spreadsheet", "a.xlsx");
    export(&report, "csv", "a");
    let tables: String =
        (1..9).filter_map(|n| std::fs::read_to_string(base.join(format!("out/a-{n:02}.csv"))).ok()).collect();
    for (image, digest) in images.iter().zip(&digests) {
        assert!(holds(&read("a.pdf"), &image_data(image)));
        assert!(holds(&read("a.xlsx"), image));
        assert!(tables.contains(&format!("SHA-256 of the picture,{digest}")), "{tables}");
    }
    export(&report, "html", "b.html");
    assert_eq!(images_of(&String::from_utf8(read("b.html")).unwrap()), images);

    // The labels that the project has on the comparison are at A and B, and one that is elsewhere has its own mark.
    let search = [("field", text(&field)), ("count", n(1.)), ("separation", n(0.005))];
    let found = first_output(&done(&base, "compare.extreme_search@1", obj(&search)));
    done(&base, "compare.point_add_labels_extremes@1", obj(&[("extremes", text(&found))]));
    export(&report, "html", "labels.html");
    let labelled = String::from_utf8(read("labels.html")).unwrap();
    for said in [
        "Highest deviation (A in the picture, where the project has a label)",
        "Lowest deviation (B in the picture, where the project has a label)",
        "The labels that the project has on this comparison are in the picture too, as far as there is room.",
    ] {
        assert!(labelled.contains(said), "{said}: {labelled}");
    }
    assert!(!labelled.contains("label (2 of this kind)"), "{labelled}");

    // A report of the project as it is now draws a lost picture anew. One that is there already says that it is missing.
    let resolved = text_at(&first, &["report"]).unwrap();
    let lost = digests[0].strip_prefix("sha256:").unwrap().to_owned();
    let remove = || {
        let mut found = 0;
        let mut folders = vec![dir.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
                if entry.is_dir() {
                    folders.push(entry);
                } else if entry.to_str().unwrap().replace('/', "").contains(&lost) {
                    std::fs::remove_file(entry).unwrap();
                    found += 1;
                }
            }
        }
        assert_eq!(found, 1);
    };
    remove();
    export(&resolved, "html", "c.html");
    let html = String::from_utf8(read("c.html")).unwrap();
    assert_eq!(images_of(&html), images[1..]);
    assert!(html.contains("The picture is missing here"), "{html}");
    export(&report, "html", "d.html");
    assert_eq!(images_of(&String::from_utf8(read("d.html")).unwrap()), images);
    assert_eq!(object(&dir, &digests[0]), images[0]);
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-11: the first picture is taken from outside of the material, whichever way the triangles of the scan go round, and
/// from where nothing stands before the two places.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_first_picture_is_taken_from_the_front() {
    // A sheet of 41 by 41 points on the block with a bump at (10, 10) and a dent at (20, 20), in millimetres.
    const SIDE: u64 = 41;
    let sheet = |z: f64, out: f64, turned: bool| {
        let near = |x: f64, y: f64, at: f64| (x - at).abs() < 0.0015 && (y - at).abs() < 0.0015;
        let height = |x, y| match (near(x, y, 0.01), near(x, y, 0.02)) {
            (true, _) => 0.0001,
            (_, true) => -0.0002,
            _ => 0.,
        };
        let at = |i: u64| (i % SIDE) as f64 * 0.001;
        let points: Vec<_> = (0..SIDE * SIDE).map(|i| (at(i), at(i / SIDE))).collect();
        let points: Vec<[f64; 3]> = points.into_iter().map(|(x, y)| [x, y, z + out * height(x, y)]).collect();
        let cells = (0..SIDE * SIDE).filter(|i| i % SIDE < SIDE - 1 && i / SIDE < SIDE - 1);
        let faces: Vec<[u64; 3]> =
            cells.flat_map(|a| [[a, a + 1, a + SIDE + 1], [a, a + SIDE + 1, a + SIDE]]).collect();
        let turn = |[a, b, c]: [u64; 3]| if turned { [a, c, b] } else { [a, b, c] };
        (points, faces.into_iter().map(turn).collect::<Vec<_>>())
    };
    // A wall beside the dent, too far from the block to be compared. It stands in the way from +x, +y and +z.
    let walled = |(mut points, mut faces): (Vec<[f64; 3]>, Vec<[u64; 3]>)| {
        let a = points.len() as u64;
        points.extend([[0.025, 0.015, 0.003], [0.025, 0.035, 0.003], [0.025, 0.035, 0.012], [0.025, 0.015, 0.012]]);
        faces.extend([[a, a + 1, a + 2], [a, a + 2, a + 3]]);
        (points, faces)
    };
    for (name, scan, from) in [
        ("up", sheet(0., 1., false), "+x, +y and +z"),
        ("down", sheet(-0.01, -1., true), "+x, +y and -z"),
        ("down-turned", sheet(-0.01, -1., false), "+x, +y and -z"),
        ("walled", walled(sheet(0., 1., false)), "-x, +y and +z"),
    ] {
        let base = temp_dir(&format!("report-front-{name}"));
        new_project(&base);
        for folder in ["in", "out"] {
            std::fs::create_dir(base.join(folder)).unwrap();
        }
        block(&base.join("in/nominal.3mf"), 5, |_, _| 0., |_, _| 0.);
        write_mesh(&base.join("in/scan.3mf"), &scan.0, &scan.1);
        let [nominal, scan] = ["nominal.3mf", "scan.3mf"].map(|file| import(&base, file));
        let (report, _) = report_of(&base, &scan, &nominal);
        export_under(&base, None, &report, "html", "a.html", &[]);
        let html = std::fs::read_to_string(base.join("out/a.html")).unwrap();
        let said = format!("Isometric view, seen from {from}. A is the highest deviation, B the lowest one.");
        assert!(html.contains(&said), "{name}: {html}");
        assert_eq!(images_of(&html).len(), 1, "{name}");
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// REQ-005: with a mark on the floor of each of two deep bores, one open to +z and one to +x, no picture shows both. The
/// second one shows the larger deviation, and the words say that no picture shows the other.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_picture_is_never_said_to_show_what_it_does_not() {
    let base = temp_dir("report-bores");
    new_project(&base);
    for folder in ["in", "out"] {
        std::fs::create_dir(base.join(folder)).unwrap();
    }
    // Two square bores, 6 mm wide and 8 mm deep, each with a floor whose middle is out of place by `floors`.
    let bores = |floors: [f64; 2]| {
        let (mut points, mut faces) = (Vec::<[f64; 3]>::new(), Vec::<[u64; 3]>::new());
        let mut patch = |at: &dyn Fn(f64, f64) -> [f64; 3]| {
            let first = points.len() as u64;
            points.extend((0..49).map(|i| at(f64::from(i % 7) * 0.001, f64::from(i / 7) * 0.001)));
            for a in (0..42).filter(|i| i % 7 < 6).map(|i| first + i) {
                faces.extend([[a, a + 1, a + 8], [a, a + 8, a + 7]]);
            }
        };
        const W: f64 = 0.006;
        const DEEP: f64 = 0.008 / W;
        let middle = |u: f64, v: f64, by: f64| if (u - 0.003).hypot(v - 0.003) < 1e-4 { by } else { 0. };
        // The surface of each patch faces along the first direction crossed with the second.
        for (put, by) in [
            (&(|[x, y, z]: [f64; 3]| [x, y, z]) as &dyn Fn([f64; 3]) -> [f64; 3], floors[0]),
            (&|[x, y, z]: [f64; 3]| [z, x - 0.03, y], floors[1]),
        ] {
            patch(&|u, v| put([u, v, middle(u, v, by)]));
            patch(&|u, v| put([0., u, v * DEEP]));
            patch(&|u, v| put([W, v, u * DEEP]));
            patch(&|u, v| put([v, 0., u * DEEP]));
            patch(&|u, v| put([u, W, v * DEEP]));
        }
        (points, faces)
    };
    for (name, floors) in [("nominal", [0.; 2]), ("scan", [0.0001, -0.0002])] {
        let (points, faces) = bores(floors);
        write_mesh(&base.join(format!("in/{name}.3mf")), &points, &faces);
    }
    let [nominal, scan] = ["nominal.3mf", "scan.3mf"].map(|file| import(&base, file));
    let (report, _) = report_of(&base, &scan, &nominal);
    export_under(&base, None, &report, "html", "a.html", &[]);
    let html = std::fs::read_to_string(base.join("out/a.html")).unwrap();
    for said in [
        "A and B are hidden by another part of the scan; the next picture shows B from another side, and no picture shows A.",
        "The same seen from +x, to show B.",
        "A is hidden by another part of the scan; no picture shows A.",
    ] {
        assert!(html.contains(said), "{said}: {html}");
    }
    assert!(!html.contains("far side") && !html.contains("shows them"), "{html}");
    assert_eq!(images_of(&html).len(), 2);
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-5 and AC-8: where pictures are forbidden the report says so in its place, and one that is made without
/// pictures says nothing about them.
#[test]
fn a_report_without_a_picture_says_why() {
    let base = temp_dir("report-no-pictures");
    new_project(&base);
    let (report, _) = bumpy_report(&base, 5);
    let forbidden = Policy {
        recording: Some(Recording::Allowed),
        window_capture: Some(Permission::Allowed),
        screenshots: Some(Permission::Forbidden),
        retention_days: Some(0),
    };
    let html = |name: &str, more: &[(&str, V)]| {
        export_under(&base, Some(forbidden), &report, "html", name, more);
        std::fs::read_to_string(base.join("out").join(name)).unwrap()
    };
    let told = html("a.html", &[]);
    assert!(
        told.contains("No picture of this comparison: the settings of this computer do not allow pictures."),
        "{told}"
    );
    assert!(images_of(&told).is_empty() && told.contains("Highest deviation"), "{told}");
    let without = html("b.html", &[("pictures", V::Bool(false))]);
    assert!(!without.contains("picture") && without.contains("Highest deviation"), "{without}");
    std::fs::remove_dir_all(base).unwrap();
}

/// `fit:best` looks from the corner that shows the largest deviations and most of the front, and says which it is.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn the_best_corner_shows_the_front() {
    let base = temp_dir("capture-best");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    let hill = |x: f64, y: f64| 0.0008 * (x * 160.).sin() * (y * 110. + 0.6).cos() - 0.00005;
    corner(&base.join("in/scan.3mf"), 61, hill, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.002).0;
    let shot = |view: &str| {
        let mut params = picture(Some(&field), true);
        let V::Obj(p) = &mut params else { panic!() };
        p.insert("view".to_owned(), text(view));
        p.extend([("width".to_owned(), n(1280.)), ("height".to_owned(), n(720.))]);
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let png = object(&dir, &text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap());
        (manifest(&dir, &e), e.result.unwrap(), png)
    };
    let explains = |m: &BTreeMap<String, V>| {
        find(&m["legend"], "remarks").is_some_and(|r| words(r).iter().any(|w| w.contains("back of a surface")))
    };
    // The block was scanned on its top, front and left.
    let (m, result, png) = shot("fit:best");
    let direction = find(&result, "direction").unwrap();
    assert_eq!(text_at(direction, &["from"]).as_deref(), Some("-x-y+z"));
    assert_eq!(&m["direction"], direction);
    let V::Arr(places) = find(direction, "places").unwrap() else { panic!() };
    let of = |p: &V| (matches!(find(p, "deviation_m"), Some(V::Num(v)) if *v > 0.), text_at(p, &["sight"]).unwrap());
    assert_eq!(places.iter().map(of).collect::<Vec<_>>(), [(false, "seen".into()), (true, "seen".into())]);
    // No back is seen from there, so the key does not explain one.
    assert!(!explains(&m));
    let (m, result, _) = shot("fit:isometric");
    assert!(!m.contains_key("direction") && find(&result, "direction").is_none());
    assert!(explains(&m));
    // The window shows each element where it was measured, not where the comparison placed it.
    let mut params = picture(None, false);
    let V::Obj(p) = &mut params else { panic!() };
    p.insert("view".to_owned(), text("fit:best"));
    let e = send(&mut files(&base), SHOT, params);
    assert!(format!("{e:?}").contains("fit:best needs field where a comparison is shown"), "{e:?}");
    if let Ok(to) = std::env::var("BEST_PNG") {
        std::fs::write(to, png).unwrap();
    }
    // The same scan with its triangles the other way round: seen from the same side, and the picture says why it is grey.
    let turned = done(&base, "mesh.invert_normals@1", obj(&[("mesh", text(&scan))]));
    let V::Arr(made) = find(&turned, "outputs").unwrap() else { panic!() };
    let inwards = text_at(&made[0], &["element"]).unwrap();
    let field = field_in(&base, (&inwards, &nominal), "none", 0.002).0;
    let mut params = picture(Some(&field), true);
    let V::Obj(p) = &mut params else { panic!() };
    p.insert("view".to_owned(), text("fit:best"));
    p.extend([("width".to_owned(), n(1280.)), ("height".to_owned(), n(720.))]);
    let e = send(&mut files(&base), SHOT, params);
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let (m, result) = (manifest(&dir, &e), e.result.unwrap());
    assert_eq!(text_at(&result, &["direction", "from"]).as_deref(), Some("-x-y+z"));
    let said = words(find(&m["legend"], "remarks").unwrap());
    assert!(
        said.contains(&"The triangles of scan and reference face opposite ways".to_owned()) && explains(&m),
        "{said:?}"
    );
    assert!(words(find(&result, "notes").unwrap()).iter().any(|w| w.contains("mesh invert-normals")));
    // A film names its views.
    let views = V::Arr(vec![text("fit:best"), text("fit:top")]);
    let mut path = turntable(1., &[]);
    let V::Obj(p) = &mut path else { panic!() };
    p.retain(|k, _| ["width", "height"].contains(&k.as_str()));
    p.extend([("views".to_owned(), views), ("frames_per_segment".to_owned(), n(2.))]);
    for film in [turntable(2., &[("start_view", text("fit:best"))]), path] {
        let e = send(&mut files(&base), RENDER, film);
        assert!(format!("{e:?}").contains("fit:best is for one picture"), "{e:?}");
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// Lines on what is below nominal, for a grey print: on the part and in the key, only when they are asked for, in both
/// looks and in a film.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn what_is_below_nominal_can_have_lines() {
    let base = temp_dir("capture-below");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    corner(&base.join("in/nominal.3mf"), 5, |_, _| 0., [0.; 3]);
    let hill = |x: f64, y: f64| 0.0008 * (x * 160.).sin() * (y * 110. + 0.6).cos() - 0.00005;
    corner(&base.join("in/scan.3mf"), 121, hill, [0.; 3]);
    let (nominal, scan) = (import(&base, "nominal.3mf"), import(&base, "scan.3mf"));
    let field = field_in(&base, (&scan, &nominal), "none", 0.002).0;
    let mark = ("mark_below_nominal", V::Bool(true));
    let shot = |legend, more: &[(&str, V)]| {
        let mut params = picture(Some(&field), legend);
        let V::Obj(p) = &mut params else { panic!() };
        p.extend(more.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
        let e = send(&mut files(&base), SHOT, params);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let png = object(&dir, &text_at(e.result.as_ref().unwrap(), &["image_digest"]).unwrap());
        (manifest(&dir, &e), png)
    };
    // Pixels right of the text that differ, and whether as many stayed as they were: the colours between the lines.
    let on_part = |a: &[u8], b: &[u8]| {
        let read = |png: &[u8]| {
            let mut reader = png::Decoder::new(std::io::Cursor::new(png.to_vec())).read_info().unwrap();
            let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
            reader.next_frame(&mut rgba).unwrap();
            (reader.info().width as usize, rgba)
        };
        let ((wide, a), (_, b)) = (read(a), read(b));
        let right = |(i, _): &(usize, _)| i % wide > wide / 2;
        let coloured = |p: &[u8]| p[0].abs_diff(p[2]) > 20;
        let pairs = a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate().filter(right);
        let (other, same): (Vec<_>, Vec<_>) = pairs.map(|(_, p)| p).partition(|(a, b)| a != b);
        (other.len(), same.iter().filter(|(a, _)| coloured(a)).count() > other.len() / 2)
    };
    let under = |m: &BTreeMap<String, V>| -> Vec<bool> {
        let V::Arr(rows) = m["legend"].clone().into_rows() else { panic!() };
        rows.iter().map(|r| find(r, "under_lines") == Some(&V::Bool(true))).collect()
    };
    let says = |m: &BTreeMap<String, V>| {
        words(find(&m["legend"], "remarks").unwrap()).contains(&"Level lines: bands below nominal".to_owned())
    };
    let (plain, first) = shot(true, &[]);
    let (off, again) = shot(true, &[("mark_below_nominal", V::Bool(false))]);
    assert!(first == again && !says(&plain) && !off.contains_key("below_nominal") && !under(&plain).contains(&true));
    let (lined, png) = shot(true, std::slice::from_ref(&mark));
    assert!(says(&lined) && png != first && lined.contains_key("below_nominal"));
    assert_eq!(under(&lined), [false, false, false, true, true]);
    // The lines are on the part, and between them nothing changed.
    let (changed, colours_stay) = on_part(&first, &png);
    assert!(changed > 2000 && colours_stay, "{changed}");
    let bytes = fid_canon::to_canonical_bytes(&lined["legend"]).unwrap();
    assert_eq!(lined["legend_digest"], text(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).as_str()));
    // The value farthest from nominal is the one below it.
    let Some(V::Num(largest)) = find(find(&lined["legend"], "facts").unwrap(), "largest_deviation_m") else { panic!() };
    assert!(*largest < -0.0008, "{largest}");
    // Without a legend the notes say it.
    let (noted, _) = shot(false, std::slice::from_ref(&mark));
    assert!(words(&noted["facts"]).contains(&"Level lines: bands below nominal".to_owned()));
    let (real, png) = shot(true, &[mark.clone(), ("look", text("realistic"))]);
    let (_, without) = shot(true, &[("look", text("realistic"))]);
    assert!(on_part(&without, &png).0 > 2000);
    assert!(says(&real) && under(&real) == under(&lined));
    let size = [("width", n(640.)), ("height", n(480.))];
    let film = |more: &[(&str, V)]| {
        let shown = [&[("field", text(&field)), ("legend", V::Bool(true))], &size[..], more].concat();
        let e = send(&mut files(&base), RENDER, turntable(2., &shown));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
        let m = manifest(&dir, &e);
        let V::Arr(frames) = &m["frames"] else { panic!() };
        let frames: Vec<_> = frames.iter().map(|f| object(&dir, &text_at(f, &["image"]).unwrap())).collect();
        (m, frames)
    };
    let ((m, lined), (_, plain)) = (film(std::slice::from_ref(&mark)), film(&[]));
    assert!(says(&m));
    for (a, b) in plain.iter().zip(&lined) {
        let (changed, colours_stay) = on_part(a, b);
        assert!(changed > 1000 && colours_stay, "{changed}");
    }
    if let Ok(to) = std::env::var("BELOW_PNG") {
        for (i, (w, h)) in [(1600., 900.), (800., 450.), (1890., 1063.), (4096., 2304.)].into_iter().enumerate() {
            // The realistic look has a limit of size on a computer without a graphics card.
            for look in ["measuring", "realistic"].into_iter().take(if w > 4000. { 1 } else { 2 }) {
                let size = [("width", n(w)), ("height", n(h)), ("view", text("fit:isometric")), ("look", text(look))];
                std::fs::write(
                    format!("{to}-{i}-{look}.png"),
                    shot(true, &[std::slice::from_ref(&mark), &size[..]].concat()).1,
                )
                .unwrap();
            }
        }
    }
    // A continuous map has no bands that a line could stand for. Without a field the picture would show it.
    let ramp = r#"{"mode":"continuous","edges_m":["-0.0002","0.0002"],"display_unit":"mm","palette":{"id":"pal.cont.seq-cvd","version":1},"out_of_range":"clamp_hatch"}"#;
    let ramp = fid_canon::parse(ramp.as_bytes()).unwrap();
    done(&base, "view.set_colormap@1", obj(&[("field", text(&field)), ("spec", ramp)]));
    let mut shot = picture(None, false);
    let V::Obj(p) = &mut shot else { panic!() };
    p.insert(mark.0.to_owned(), mark.1);
    let e = send(&mut files(&base), SHOT, shot);
    assert!(format!("{e:?}").contains("needs a colour map with bands"), "{e:?}");
    std::fs::remove_dir_all(base).unwrap();
}
