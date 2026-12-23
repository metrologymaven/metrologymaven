#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_render_oracle::{
    fixtures::*,
    probe::{probe, ResultPixel},
    raster::*,
};

#[test]
fn analytical_face_ids_and_determinism() {
    let (scene, view) = fixture("golden-cube").unwrap();
    let image = render(&scene, &view, [640, 480], Path::Mesh).unwrap();
    assert_eq!(image, render(&scene, &view, [640, 480], Path::Mesh).unwrap());
    for (x, y, id) in [(416, 266, 101), (320, 138, 103), (244, 277, 105)] {
        assert_eq!(image.ids[y * 640 + x][0], id);
    }
    let bytes: Vec<_> = image.rgba.into_iter().flatten().collect();
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
    assert_eq!(digest.as_str(), include_str!("../../../fixtures/viz/golden-cube/reference.sha256").trim());
}

#[test]
fn grid_and_stack() {
    let (scene, view) = fixture("points-grid").unwrap();
    let image = render(&scene, &view, [640, 640], Path::Points).unwrap();
    for i in 0..100 {
        let at = (32 + i / 10 * 64) * 640 + 32 + i % 10 * 64;
        assert_eq!(image.ids[at], [7, i as u32]);
    }
    let (mut scene, view) = fixture("transp-stack").unwrap();
    let a = render(&scene, &view, [96, 96], Path::Transp).unwrap();
    scene.meshes.reverse();
    assert_eq!(a, render(&scene, &view, [96, 96], Path::Transp).unwrap());
    assert_eq!(a.rgba[48 * 96 + 48], [99, 137, 188, 255]);
}

#[test]
fn interior_probes() {
    let (mut scene, view) = fixture("points-bins").unwrap();
    let queries: Vec<_> = (0..1000).map(|i| [7, i]).collect();
    let a = render(&scene, &view, [640, 640], Path::Lut).unwrap();
    let results = probe([640, 640], &a.rgba, &a.ids, &queries).unwrap();
    assert_eq!(results, probe([640, 640], &a.rgba, &a.ids, &queries).unwrap());
    for (i, result) in results.iter().enumerate() {
        let ResultPixel::Visible { colour, .. } = result else { panic!("missing {i}") };
        let [r, g, b] = lut(i as u32).map(|v| srgb(v.into()));
        assert_eq!(*colour, [r, g, b, 255]);
    }
    let many = probe([640, 640], &a.rgba, &a.ids, &vec![[7, 0]; 100_000]).unwrap();
    assert_eq!(many.len(), 100_000);
    scene.meshes.push(plane(11, 0.5, [1., 0., 0.]));
    let b = render(&scene, &view, [640, 640], Path::Lut).unwrap();
    assert_eq!(probe([640, 640], &b.rgba, &b.ids, &[[7, 500]]).unwrap(), [ResultPixel::NotVisible]);
    let solid = probe([6, 6], &[[0; 4]; 36], &[[2, 1]; 36], &[[2, 1]]).unwrap();
    assert_eq!(solid, [ResultPixel::Visible { x: 2, y: 2, colour: [0; 4] }]);
}

#[test]
fn glyph_edges_and_depth_ties() {
    let (mut scene, view) = fixture("points-grid").unwrap();
    let mut duplicate = scene.points[0].1[0];
    duplicate.id = [3, 2];
    scene.points[0].1.push(duplicate);
    duplicate.id = [3, 1];
    scene.points[0].1.push(duplicate);
    let a = render(&scene, &view, [640, 640], Path::Glyph).unwrap();
    assert_eq!(a.ids[32 * 640 + 32], [3, 1]);
    assert_eq!(a.ids[31 * 640 + 31], [0, 0]);
    let (scene, view) = fixture("golden-cube").unwrap();
    let edges = render(&scene, &view, [64, 64], Path::Edges).unwrap();
    assert!(edges.ids.iter().any(|i| i[0] != 0));
    let filled = render(&scene, &view, [64, 64], Path::Mesh).unwrap();
    assert_ne!(edges.ids, filled.ids);
}

/// A contour lies on a body, where it ends before something farther away, and nowhere else.
#[test]
fn a_contour_marks_the_end_of_a_body_and_no_slope() {
    use fid_view_state::draw::{contour_width, Paint, Triangle, Vertex, CONTOUR_STEP_PX};
    let size = [300_u32, 300];
    let black = |image: &Image, x: usize, y: usize| image.ids[y * 300 + x] != [0, 0] && image.rgba[y * 300 + x][0] < 60;
    // A plate in the middle, 2 of 3 units wide, so 200 of 300 pixels; one unit is 100 pixels.
    let scene = |zs: &[(f64, f64)], paint: Paint| {
        let mut scene = fixture("points-grid").unwrap().0;
        scene.points.clear();
        for (i, (z, half)) in zs.iter().enumerate() {
            let mut p = plane(i as u32 + 1, *z, [0.9; 3]);
            p.triangles.iter_mut().for_each(|t| t.paint = paint);
            p.vertices.iter_mut().for_each(|v| (0..2).for_each(|k| v.position[k] *= half));
            scene.meshes.push(p);
        }
        scene
    };
    let view = ortho(300, 300);
    let width = contour_width(size[1]);
    assert!((2. ..=3.).contains(&contour_width(1080)) && (2. ..3.).contains(&width));
    let row = |image: &Image| (0..300).filter(|&x| black(image, x, 150)).collect::<Vec<_>>();
    // Against the background: two pixels at each end, on the body and not beside it.
    let one = render(&scene(&[(0., 1.)], Paint::Flat), &view, size, Path::Mesh).unwrap();
    assert_eq!(row(&one), [50, 51, 248, 249]);
    // A lit body has none: its shades show its shape.
    let lit = render(&scene(&[(0., 1.)], Paint::Lit), &view, size, Path::Mesh).unwrap();
    assert!(!black(&lit, 50, 150) && !black(&lit, 51, 150));
    // A step within one picture: deep enough it has a line on the nearer body, and shallow none.
    let deep = CONTOUR_STEP_PX / 100.;
    for (step, line) in [(deep * 1.1, true), (deep * 0.9, false)] {
        let two = render(&scene(&[(0., 1.), (step, 0.5)], Paint::Flat), &view, size, Path::Mesh).unwrap();
        let inner: Vec<_> = row(&two).into_iter().filter(|x| (60..240).contains(x)).collect();
        assert_eq!(inner, if line { vec![100, 101, 198, 199] } else { vec![] }, "{step}");
    }
    // A body right before the far end of the view has one too, however thin the rest of the view is.
    let mut tight = view.clone();
    tight.camera.far_m = 3.01;
    let one = render(&scene(&[(0., 1.)], Paint::Flat), &tight, size, Path::Mesh).unwrap();
    assert_eq!(row(&one), [50, 51, 248, 249]);

    // A strip keeps its colours on most of it, from one pixel on, straight or slanting: they are the
    // data. The two lines take little more than a third of its light at most.
    let light = |c: u8| ((f64::from(c) / 255. + 0.055) / 1.055).powf(2.4);
    for pixels in [1, 2, 3, 4, 6, 10] {
        for slanting in [false, true] {
            let mut thin = scene(&[(0., 1.)], Paint::Flat);
            for v in &mut thin.meshes[0].vertices {
                v.position[0] *= f64::from(pixels) / 200.;
                if slanting {
                    v.position[0] += 0.7 * v.position[1];
                }
            }
            let image = render(&thin, &view, size, Path::Mesh).unwrap();
            let on: Vec<_> = (0..300 * 300).filter(|&i| image.ids[i] != [0, 0]).collect();
            let mean = on.iter().map(|&i| light(image.rgba[i][0])).sum::<f64>() / on.len() as f64;
            assert!(on.len() > 150 && mean > 0.9 * 0.62, "{pixels} {slanting}: {mean}");
        }
    }

    // A body behind a slit does not end at the nearer ones beside it.
    let mut slit = scene(&[(0., 1.)], Paint::Flat);
    for (id, side) in [(7, -1.), (8, 1.)] {
        let mut near = plane(id, 1., [0.9, 0., 0.]);
        near.vertices.iter_mut().for_each(|v| v.position[0] = v.position[0] * 0.2 + side * 0.205);
        slit.meshes.push(near);
    }
    let image = render(&slit, &view, size, Path::Mesh).unwrap();
    let seen: Vec<_> = (130..170).filter(|&x| image.ids[150 * 300 + x][0] == 1).collect();
    assert_eq!((seen.len(), seen.iter().any(|&x| black(&image, x, 150))), (1, false));

    // A crease and a rough surface that fall 20 to 30 pixels from one to the next end nowhere inside.
    let relief = |height: &dyn Fn(usize, usize) -> f64| {
        let mut m = scene(&[(0., 1.)], Paint::Flat).meshes.remove(0);
        let (colour, n) = ([0.9; 3], 40);
        m.vertices.clear();
        m.triangles.clear();
        for i in 0..=n {
            for j in 0..=n {
                let [x, y] = [i, j].map(|v| v as f64 / 20. - 1.);
                m.vertices.push(Vertex::at([x, y, height(i, j)], [0., 0., 1.]));
                if i < n && j < n {
                    let at = (i * (n + 1) + j) as u32;
                    let (right, up) = (at + n as u32 + 1, at + 1);
                    for corners in [[at, right, right + 1], [at, right + 1, up]] {
                        m.triangles.push(Triangle { id: [1, 0], corners, colour, paint: Paint::Flat });
                    }
                }
            }
        }
        let mut scene = scene(&[], Paint::Flat);
        scene.meshes.push(m);
        let mut deep = view.clone();
        deep.camera.far_m = 100.;
        render(&scene, &deep, size, Path::Mesh).unwrap()
    };
    let ridge = relief(&|i, _| if i < 20 { 0. } else { -1.5 * (i as f64 - 20.) });
    let mut seed = 41_u32;
    let rough: Vec<f64> = (0..41 * 41)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed >> 16) / 65536.
        })
        .collect();
    let rough = relief(&|i, j| -1.25 * i as f64 + 0.25 * rough[i * 41 + j]);
    for image in [ridge, rough] {
        let inside = (55..245).flat_map(|y| (55..245).map(move |x| (x, y)));
        assert_eq!(inside.filter(|&(x, y)| black(&image, x, y)).count(), 0);
        assert!(black(&image, 50, 150) && black(&image, 249, 150));
    }
    // The end of a round body of 1000 pixels radius is its last pixel, wherever that lies.
    for part in 0..40 {
        let mut limb = scene(&[(0., 1.)], Paint::Flat);
        let m = &mut limb.meshes[0];
        m.vertices.clear();
        m.triangles.clear();
        for i in 0..=600_u32 {
            let a = f64::from(i) / 1000.;
            let [x, z] = [10. * a.cos() - 9.1 + f64::from(part) / 4000., 10. * a.sin() - 10.];
            m.vertices.extend([-1., 1.].map(|y| Vertex::at([x, y, z], [0., 0., 1.])));
            if i < 600 {
                for corners in [[2 * i, 2 * i + 1, 2 * i + 3], [2 * i, 2 * i + 3, 2 * i + 2]] {
                    m.triangles.push(Triangle { id: [1, 0], corners, colour: [0.9; 3], paint: Paint::Flat });
                }
            }
        }
        let mut far = view.clone();
        far.camera.far_m = 100.;
        let image = render(&limb, &far, size, Path::Mesh).unwrap();
        let last = (0..300).rfind(|&x| image.ids[150 * 300 + x] != [0, 0]).unwrap();
        assert!(last > 200 && black(&image, last, 150) && black(&image, last - 1, 150), "{part}");
        assert!(!black(&image, last - 4, 150), "{part}");
    }

    // A steep plane is no step, in both projections, however far it falls from pixel to pixel.
    for perspective in [false, true] {
        let mut view = view.clone();
        view.camera.far_m = 100.;
        if perspective {
            view.camera.projection = fid_view_state::state::Projection::Perspective { fov_y_rad: 0.9 };
        }
        let mut steep = scene(&[(0., 1.)], Paint::Flat);
        steep.meshes[0].vertices.iter_mut().for_each(|v| v.position[2] = -30. * (v.position[0] + 1.) - 1.);
        let image = render(&steep, &view, size, Path::Mesh).unwrap();
        let on: Vec<_> = (0..300).filter(|&x| image.ids[150 * 300 + x] != [0, 0]).collect();
        let (first, last) = (on[0], on[on.len() - 1]);
        assert!(last - first > 60, "{perspective}");
        assert!((first + 4..last - 3).all(|x| !black(&image, x, 150)), "{perspective}");
        assert!(black(&image, first, 150) && black(&image, last, 150), "{perspective}");
    }
}
