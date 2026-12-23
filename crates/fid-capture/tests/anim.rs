//! VIZ.CAPTURE.ANIM at the library level: AC-2 to AC-5 on the golden cube. The command itself is
//! tested in `fid-compose` (`tests/capture.rs`).
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_capture::rec::policy::*;
use fid_capture::{
    anim::{self, AnimError, Axis, Frame},
    shot::{self, Background, Format, ShotError, THEME},
};
use fid_render::headless::Renderer;
use fid_render_oracle::fixtures::cube;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Scene},
    state::{default_view_state, Projection, ViewState},
};
use std::collections::BTreeMap;

fn start(w: u32, h: u32) -> ViewState {
    let mut v = default_view_state(w, h);
    v.camera.eye_m = [4., -3., 2.5];
    v.camera.target_m = [0.1, 0.2, 0.];
    v.camera.up = [0., 0., 1.];
    v.camera.near_m = 0.5;
    v.camera.far_m = 20.;
    v
}
fn close(a: [f64; 3], b: [f64; 3], tol: f64) {
    assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol), "{a:?} {b:?}");
}

#[test]
fn ac3_frame_9_of_36_is_a_quarter_turn() {
    let s = start(320, 240);
    let axis = Axis::parse("0,0,0:0,0,1").unwrap();
    let frames = anim::turntable(&s, &axis, anim::parse_angle("360").unwrap(), 36).unwrap();
    assert_eq!(frames.len(), 36);
    assert_eq!(frames[0], s);
    let c = frames[9].camera;
    close(c.eye_m, [3., 4., 2.5], 1e-12);
    close(c.target_m, [-0.2, 0.1, 0.], 1e-12);
    close(c.up, [0., 0., 1.], 1e-12);
    // Lengths with a unit are the same as in metres, to the bit. The direction has none.
    let metres = Axis::parse("0.01,-0.0127,0.005:0,0,1").unwrap();
    for same in ["10mm,-0.5in,5mm:0,0,1", "1 cm, -12.7 mm, 5000um:0,0,1", "0.01m,-12700\u{b5}m,0.005:0,0,2"] {
        assert_eq!(Axis::parse(same).unwrap(), metres, "{same}");
    }
    for bad in ["1mm,2mm,3mm:0mm,0mm,1mm", "1ft,0,0:0,0,1", "mm,0,0:0,0,1", "1 m m,0,0:0,0,1", "1,5mm,0,0:0,0,1"] {
        assert_eq!(Axis::parse(bad), Err(AnimError::InvalidAxis), "{bad}");
    }
    // Away from a quarter turn: the angle from a plain library sine, about a shifted, tilted axis.
    let axis = Axis::parse("1,2,3:0,3,4").unwrap();
    let frames = anim::turntable(&s, &axis, -90., 36).unwrap();
    let k = [0., 0.6, 0.8];
    let arm = |p| {
        let d = sub(p, [1., 2., 3.]);
        let along = dot(d, k);
        (along, sub(d, k.map(|v| v * along)))
    };
    for (i, f) in frames.iter().enumerate() {
        let ((z0, a), (z, b)) = (arm(s.camera.eye_m), arm(f.camera.eye_m));
        assert!((z - z0).abs() < 1e-12);
        let cos = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt();
        assert!((cos - (i as f64 * 2.5).to_radians().cos()).abs() < 1e-12, "{i}");
        f.to_canonical_bytes().unwrap();
    }
}

#[test]
fn ac4_a_path_shows_the_saved_cameras_exactly() {
    let (front, mut iso) = (start(320, 240), start(320, 240));
    iso.camera.eye_m = [-5., 1., 4.];
    iso.camera.target_m = [0.3, -0.2, 0.1];
    iso.camera.projection = Projection::Perspective { fov_y_rad: 0.5 };
    let mut last = iso.clone();
    last.camera.eye_m = [0.2, 0.3, 6.];
    last.camera.up = [0., 1., 0.];
    let frames = anim::path(&[front.clone(), iso.clone()], 10, None).unwrap();
    assert_eq!((frames.len(), &frames[0], &frames[9]), (10, &front, &iso));
    for (i, f) in frames.iter().enumerate() {
        let t = i as f64 / 9.;
        let (a, b) = (front.camera.target_m, iso.camera.target_m);
        close(f.camera.target_m, std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t), 1e-12);
        // The distance changes evenly, so the camera never passes nearer than its ends are.
        let far = |c: &fid_view_state::state::Camera| dot(sub(c.target_m, c.eye_m), sub(c.target_m, c.eye_m)).sqrt();
        let want = far(&front.camera) + (far(&iso.camera) - far(&front.camera)) * t;
        assert!((far(&f.camera) - want).abs() < 1e-12);
        f.digest().unwrap();
        // The view directions turn at a constant rate.
        if (1..9).contains(&i) {
            let dir = |v: &ViewState| fid_view_state::draw::unit(sub(v.camera.target_m, v.camera.eye_m));
            let step = |i: usize| dot(dir(&frames[i]), dir(&frames[i + 1]));
            assert!(step(i) > 0.9);
        }
    }
    let frames = anim::path(&[front.clone(), iso.clone(), last.clone()], 10, None).unwrap();
    assert_eq!((frames.len(), &frames[9], &frames[19]), (20, &iso, &last));
    assert_ne!(frames[10], iso, "a saved view is shown once");
    let mut flat = iso.clone();
    flat.camera.projection = Projection::Ortho { height_m: 2. };
    assert_eq!(anim::path(&[front.clone(), flat], 10, None), Err(AnimError::InvalidPath));
    assert_eq!(anim::path(&[front], 10, None), Err(AnimError::InvalidPath));
}

/// Views of opposite sides and equal views, around a point that stands beside the target.
#[test]
fn a_flight_around_a_point_keeps_its_place_in_the_picture() {
    let centre = [0.4, -0.1, 0.2];
    let framed = |dir: [f64; 3]| {
        let mut v = start(320, 240);
        let ahead = unit(dir);
        let right = unit(cross(ahead, [0., 0., 1.]));
        v.camera.up = [0., 0., 1.];
        v.camera.target_m = std::array::from_fn(|k| centre[k] - 0.5 * right[k]);
        v.camera.eye_m = std::array::from_fn(|k| v.camera.target_m[k] - 4. * ahead[k]);
        v
    };
    let (front, side, rear) = (framed([0., 1., 0.]), framed([-1., 0., 0.]), framed([0., -1., 0.]));
    for (a, b) in [(&front, &side), (&front, &rear), (&front, &front)] {
        let frames = anim::path(&[a.clone(), b.clone()], 9, Some(centre)).unwrap();
        assert_eq!((&frames[0], &frames[8]), (a, b));
        for f in &frames {
            let c = f.camera;
            let ahead = unit(sub(c.target_m, c.eye_m));
            let right = unit(cross(ahead, c.up));
            let v = sub(centre, c.eye_m);
            close([dot(v, right), dot(v, cross(right, ahead)), dot(v, ahead)], [0.5, 0., 4.], 1e-12);
        }
    }
}

#[test]
fn ac5_sizes_axes_and_angles_are_refused() {
    assert_eq!(anim::check_size(3600, 16, 16), Ok(3600));
    assert_eq!(anim::check_size(5000, 16, 16), Err(AnimError::AnimationTooLarge));
    assert_eq!(anim::check_size(965, 3840, 2160), Err(AnimError::AnimationTooLarge));
    assert_eq!(anim::check_size(0, 16, 16), Err(AnimError::NoFrames));
    for bad in ["", "0,0,0", "0,0,0:0,0,0", "0,0:0,0,1", "0,0,0:0,0,1:1", "0,0,x:0,0,1", "0,0,0:nan,0,1"] {
        assert_eq!(Axis::parse(bad), Err(AnimError::InvalidAxis), "{bad}");
    }
    for bad in ["", "0", "inf", "3601", "x"] {
        assert_eq!(anim::parse_angle(bad), Err(AnimError::InvalidAngle), "{bad}");
    }
}

fn render(r: &mut Renderer, format: Format) -> Vec<u8> {
    let scene = Scene { meshes: vec![cube()], ..Scene::default() };
    let axis = Axis::parse("0,0,0:0,0,1").unwrap();
    let mut frames = vec![];
    for view in anim::turntable(&start(format.width, format.height), &axis, 360., 6).unwrap() {
        let still = shot::still(r, &scene, usize::MAX, &view, format).unwrap();
        assert_eq!(still.rgba.len(), (format.width * format.height * 4) as usize);
        let png = shot::png(&still).unwrap();
        let image = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&png).0);
        frames.push(Frame { image, render: still.render.image_sha256, view });
    }
    let distinct: std::collections::BTreeSet<_> = frames.iter().map(|f| f.image).collect();
    // Opposite faces of the cube have one colour, so half a turn may give the same pixels again.
    assert!((3..=6).contains(&distinct.len()), "{}", distinct.len());
    anim::manifest(BTreeMap::from([("adapter".into(), V::Str("test".into()))]), &frames).unwrap()
}

#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn ac2_two_renders_give_the_same_manifest_and_backgrounds_are_exact() {
    let mut r = Renderer::new(true).unwrap();
    for supersample in [1, 2] {
        let format = Format {
            width: 160,
            height: 120,
            background: THEME,
            supersample,
            look: Default::default(),
            hollows: &[],
            contact_shadow: false,
        };
        let first = render(&mut r, format);
        assert_eq!(first, render(&mut r, format));
        assert_eq!(first, render(&mut Renderer::new(true).unwrap(), format));
        let V::Obj(m) = fid_canon::parse(&first).unwrap() else { panic!() };
        let V::Arr(rows) = &m["frames"] else { panic!() };
        assert_eq!((rows.len(), &m["frame_count"]), (6, &V::Num(6.)));
    }
    let scene = Scene { meshes: vec![cube()], ..Scene::default() };
    let mut corner = |background, supersample| {
        let format = Format {
            width: 160,
            height: 120,
            background,
            supersample,
            look: Default::default(),
            hollows: &[],
            contact_shadow: false,
        };
        shot::still(&mut r, &scene, usize::MAX, &start(160, 120), format).unwrap().rgba[..4].to_vec()
    };
    for n in [1, 3] {
        assert_eq!(corner(Background::Solid([255, 128, 7]), n), [255, 128, 7, 255]);
        assert_eq!(corner(Background::Transparent, n)[3], 0);
    }
    let small = Format {
        width: 15,
        height: 120,
        background: THEME,
        supersample: 1,
        look: Default::default(),
        hollows: &[],
        contact_shadow: false,
    };
    assert!(matches!(
        shot::still(&mut r, &scene, usize::MAX, &start(15, 120), small),
        Err(ShotError::SizeExceedsAdapterLimit)
    ));
}

#[test]
fn an_unreadable_policy_refuses_stills_and_video() {
    let closed = RecordingPolicy::default();
    assert!(!closed.check(MediaKind::Screenshot).is_allowed());
    assert!(!closed.check(MediaKind::ViewportVideo).is_allowed());
}

/// `VIZ.CAPTURE.SHOT` AC-2: the picture of the golden scene is the golden, within its tolerance.
#[test]
#[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
fn a_still_of_the_golden_cube_matches_the_golden() {
    use fid_render_oracle::{fixtures::fixture, gate, raster};
    let mut r = Renderer::new(true).unwrap();
    let goldens = include_str!("../../../fixtures/viz/goldens/paths.toml");
    let entries = gate::registry(goldens, include_str!("../../fid-render/shaders/manifest.toml")).unwrap();
    let entry = entries.iter().find(|e| e.id == "golden-cube").unwrap();
    let (scene, view) = fixture("golden-cube").unwrap();
    let reference = raster::render(&scene, &view, entry.size, raster::Path::Mesh).unwrap();
    let [width, height] = entry.size;
    let black = Background::parse("solid:#000000").unwrap();
    let still = shot::still(
        &mut r,
        &scene,
        usize::MAX,
        &view,
        Format {
            width,
            height,
            background: black,
            supersample: 1,
            look: Default::default(),
            hollows: &[],
            contact_shadow: false,
        },
    )
    .unwrap();
    assert_eq!(still.render.scene_digest, scene.digest());
    assert_eq!(still.render.view_digest, view.digest().unwrap());
    let rgba: Vec<[u8; 4]> = still.rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
    // A still has no identity buffer, so only the colours are compared.
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    gate::compare(entry, &reference, &rgba, &reference.ids, out).unwrap();
}
