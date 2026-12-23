#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]
use fid_overlay::cmap::{
    lut::{self, Lut},
    rebin::Viewport,
    spec::*,
};
use fid_render::{
    headless::{HeadlessError, Renderer},
    lod::{attr::Style as PointStyle, raster::PointPass},
};
use fid_render_oracle::{
    fixtures::ortho,
    probe::{probe, ResultPixel},
    raster,
};
use fid_scan_cmp::{
    band::{Binned, ScalarField, EDGE_LIMITED, NO_DATA},
    DevStatus,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::draw::{Scene, Sprite};
use std::collections::BTreeSet;

mod common;
use common::TestDispatch;

/// The colour that no palette has (D-094), not the band around zero.
const NO_DATA_RGBA: [u8; 4] = [0x30, 0x30, 0x30, 255];
const FIVE: &str = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
fn setup(values: &[f64], status: &[DevStatus], continuous: bool) -> (Lut, Binned) {
    let catalogue = Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
    let mut maps = Maps::new(
        Uuid::from_u128(1),
        BTreeSet::from(["dev1".into()]),
        Catalogue::shipped(Resolution::FiveStepCvd).unwrap(),
    );
    let mut json = FIVE.to_owned();
    if continuous {
        json =
            json.replace("stepped", "continuous").replace("pal.step.cvd", "pal.cont.seq-a").replace("0.0005", "0.0004");
    }
    maps.set_colormap_json("dev1", json.as_bytes()).unwrap();
    let map = maps.get("dev1").unwrap();
    let digest = Digest::from_bytes([72; 32]);
    let mut viewport = Viewport::default();
    let request = viewport.change(digest, map).unwrap().unwrap();
    let bins = request.run(&TestDispatch(ScalarField { digest, values, status, weights: None }), &|| false).unwrap();
    assert!(viewport.complete(request, Ok(bins)));
    (Lut::new(map, &catalogue, digest).unwrap(), viewport.shown().unwrap().clone())
}
fn software() -> Option<Renderer> {
    match Renderer::new(true) {
        Ok(r) => Some(r),
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of the colour map").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
fn linear(c: u8) -> f32 {
    let s = f32::from(c) / 255.;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}
#[test]
fn stepped_500_kernel_probes_match_reference_swatches_and_gpu() {
    let values: Vec<_> = (0..10000).map(|i| f64::from(i - 5000) / 8e6).collect();
    let positions: Vec<_> =
        (0..10000).map(|i| [(f64::from(i % 100) - 49.5) * 0.03, (f64::from(i / 100) - 49.5) * 0.03, 0.]).collect();
    let status: Vec<_> = (0..10000).map(|i| if i % 137 == 0 { DevStatus::NoMatch } else { DevStatus::Valid }).collect();
    let (lut, mut bins) = setup(&values, &status, false);
    let swatches =
        [[1, 70, 140, 255], [103, 163, 224, 255], [245, 245, 245, 255], [225, 153, 86, 255], [135, 61, 2, 255]];
    assert_eq!(lut.swatches()[..5], swatches);
    let expected = |i: usize| if bins.bins[i] == NO_DATA { NO_DATA_RGBA } else { swatches[bins.bins[i] as usize] };
    let view = ortho(640, 640);
    let sprites = positions
        .iter()
        .enumerate()
        .map(|(i, &position)| {
            let [r, g, b, _] = expected(i);
            Sprite { id: [8, i as u32], position, colour: [r, g, b].map(linear), size_px: 4 }
        })
        .collect();
    let scene = Scene { meshes: vec![], points: vec![(Uuid::from_u128(8), sprites)], ..Scene::default() };
    let reference = raster::render(&scene, &view, [640, 640], raster::Path::Lut).unwrap();
    let ids: Vec<_> = (0..500).map(|i| [8, i * 37 % 10000]).collect();
    let verify = |rgba: &[[u8; 4]], pixels: &[[u32; 2]]| {
        for (sample, id) in probe([640, 640], rgba, pixels, &ids).unwrap().into_iter().zip(&ids) {
            let ResultPixel::Visible { colour, .. } = sample else { panic!("invisible {id:?}") };
            assert_eq!(colour, expected(id[1] as usize), "{id:?}");
        }
    };
    verify(&reference.rgba, &reference.ids);
    let (chunk, material) = lut.stepped(&bins, &positions).unwrap();
    if let Some(mut r) = software() {
        let image = r
            .render_points(
                PointPass {
                    view,
                    chunk,
                    style: PointStyle { size_px: 4., ..Default::default() },
                    material,
                    render_id: 8,
                    index_base: 0,
                    total: 10000,
                },
                None,
            )
            .unwrap();
        verify(&image.rgba, &image.ids);
    }
    bins.band_set_digest = Digest::from_bytes([2; 32]);
    assert!(matches!(lut.stepped(&bins, &positions), Err(lut::Error::Stale)));
}

#[test]
fn rounded_values_never_override_kernel_outliers_or_no_data() {
    // The kernel puts a value at the lowest edge into the outer bin; it is not beyond the range.
    probe_ramp(1., 3);
    probe_ramp(-1., 0);
}

fn probe_ramp(side: f64, bin: u16) {
    let end = 0.0004_f64;
    let high = f64::from_bits(end.to_bits() + 1);
    assert!(high > end && f64::from(high as f32) < end);
    let values = [high, -high, side * end, 0.];
    let mut status = [DevStatus::Valid; 4];
    status[3] = DevStatus::Excluded;
    let (lut, bins) = setup(&values, &status, true);
    assert_eq!(bins.bins, [4, 0, bin, NO_DATA]);
    let positions = [[-1., 0., 0.], [-0.35, 0., 0.], [0.35, 0., 0.], [1., 0., 0.]];
    let (chunk, material) = lut.continuous(&bins, &positions, &values).unwrap();
    let Some(mut r) = software() else {
        return;
    };
    let image = r
        .render_points(
            PointPass {
                view: ortho(256, 256),
                chunk,
                material,
                style: PointStyle { size_px: 32., ..Default::default() },
                render_id: 8,
                index_base: 0,
                total: 4,
            },
            None,
        )
        .unwrap();
    let palette = lut.swatches();
    let at_edge = if side > 0. { palette[palette.len() - 2] } else { palette[0] };
    for (i, &base) in [palette[palette.len() - 2], palette[0], at_edge, NO_DATA_RGBA].iter().enumerate() {
        let mut dark = 0;
        let mut solid = 0;
        for (k, &id) in image.ids.iter().enumerate() {
            if id != [8, i as u32] {
                continue;
            }
            if i < 2 && (k % 256 + k / 256) % 6 < 2 {
                assert!(image.rgba[k][..3].iter().zip(base).all(|(&a, b)| a <= b));
                assert_ne!(image.rgba[k], base);
                dark += 1;
            } else {
                assert_eq!(image.rgba[k], base);
                solid += 1;
            }
        }
        assert!(solid > 0);
        assert_eq!(dark > 0, i < 2);
    }
}

/// A point limited by an edge looks neither like its value nor like a point without one.
#[test]
fn edge_limited_points_are_a_class_of_their_own() {
    let values = [0.; 3];
    let (lut, mut bins) = setup(&values, &[DevStatus::Valid; 3], false);
    let positions = [[0.; 3]; 3];
    let mut look = |bin: u16| {
        bins.bins[0] = bin;
        format!("{:?}", lut.stepped(&bins, &positions).unwrap().0)
    };
    let own = bins_of(&mut look);
    assert!(own[0] != own[1] && own[0] != own[2]);
}
fn bins_of(look: &mut dyn FnMut(u16) -> String) -> [String; 3] {
    [EDGE_LIMITED, NO_DATA, 2].map(look)
}
