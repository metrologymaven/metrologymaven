//! Performance-optimization safety net for `fid-overlay`:
//! - `Catalogue::shipped` repeated-call D0 identity (`Native` & `FiveStepCvd`)
//! - `Lut::stepped` & `Lut::continuous` boundary/NaN/NoMatch clamping & swatch parity
//! - `LabelSet` high-cardinality add/edit/placement/remove + canonical round-trip & D0 digest
//! - `status::Palette::locked` & `delta_e2000_under` invariance across all 4 themes × 4 Vision modes
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_overlay::{
    cmap::{
        lut::Lut,
        rebin::Viewport,
        spec::{Catalogue, Maps, Palette as CmapPalette, Resolution},
    },
    label::model::{
        add_label, edit_label, remove_label, AddLabelParams, EditLabelParams, ElementRef, Field, LabelSet,
        RemoveLabelParams, SourceCatalog, SourceRef, Template, ViewKey, TYPE_COMPARISON_POINT,
    },
    status::{
        colour::{delta_e2000_under, Vision},
        DisplayState, Palette, PaletteGuardConfig, Slot, Theme,
    },
};
use fid_project::live_source;
use fid_scan_cmp::{
    band::{ScalarField, NO_DATA},
    DevStatus,
};
use fid_types::Digest;
use fid_uuid::Uuid;

mod common;
use common::TestDispatch;

const FIVE: &str = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");

#[test]
fn catalogue_and_lut_stepped_continuous_edge_cases_are_exact() {
    for res in [Resolution::Native, Resolution::FiveStepCvd] {
        let c1 = Catalogue::shipped(res).unwrap();
        let c2 = Catalogue::shipped(res).unwrap();
        let pal = CmapPalette { id: "pal.step.cvd".into(), version: 1 };
        assert_eq!(c1.colours(&pal), c2.colours(&pal), "Catalogue::shipped must be deterministic across calls");
    }

    // Boundary & degenerate deviation values: far below, exact edges, zero, far above, NoMatch.
    let values =
        vec![-1.0, -0.0005, -0.000499999, -0.00025, -1e-12, 0.0, 1e-12, 0.00025, 0.0005, 1.0, f64::NAN, 0.0001];
    let status = vec![
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::Valid,
        DevStatus::NoMatch,
        DevStatus::NoMatch,
    ];
    let positions: Vec<[f64; 3]> = (0..values.len()).map(|i| [i as f64 * 0.01, 0.0, 0.0]).collect();

    for continuous in [false, true] {
        let cat = Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
        let mut maps = Maps::new(
            Uuid::from_u128(1),
            BTreeSet::from(["dev1".into()]),
            Catalogue::shipped(Resolution::FiveStepCvd).unwrap(),
        );
        let mut json = FIVE.to_owned();
        if continuous {
            json = json
                .replace("stepped", "continuous")
                .replace("pal.step.cvd", "pal.cont.seq-a")
                .replace("0.0005", "0.0004");
        }
        maps.set_colormap_json("dev1", json.as_bytes()).unwrap();
        let map = maps.get("dev1").unwrap();
        let digest = Digest::from_bytes([42; 32]);

        let mut vp = Viewport::default();
        let req = vp.change(digest, map).unwrap().unwrap();
        let bins = req
            .run(&TestDispatch(ScalarField { digest, values: &values, status: &status, weights: None }), &|| false)
            .unwrap();
        assert!(vp.complete(req, Ok(bins)));
        let shown = vp.shown().unwrap();
        assert_eq!(shown.bins[10], NO_DATA);
        assert_eq!(shown.bins[11], NO_DATA);
        // Valid points must be monotonically ordered across bins from lowest to highest.
        for w in shown.bins[0..10].windows(2) {
            assert!(w[0] <= w[1], "binned values must be monotonic across sorted inputs: {w:?}");
        }
        assert_eq!(shown.bins[0], 0, "far-underflow point must fall in lowest bin 0");
        assert!(shown.bins[9] > shown.bins[0], "far-overflow point must fall in top bin");

        let lut = Lut::new(map, &cat, digest).unwrap();
        if continuous {
            let (c1, m1) = lut.continuous(shown, &positions, &values).unwrap();
            let (c2, _) = lut.continuous(shown, &positions, &values).unwrap();
            assert_eq!(c1.points.len(), values.len());
            for (a, b) in c1.points.iter().zip(c2.points.iter()) {
                assert_eq!(a.0, b.0);
            }
            // Out-of-range endpoints (0 and 9) must set hatch bit (1 << 18); interior points must not.
            assert_ne!(c1.points[0].0[2] & (1 << 18), 0, "under-range continuous point must set hatch bit");
            assert_ne!(c1.points[9].0[2] & (1 << 18), 0, "over-range continuous point must set hatch bit");
            assert_eq!(c1.points[5].0[2] & (1 << 18), 0, "zero-deviation interior point must not hatch");
            match m1 {
                fid_render::lod::attr::Material::Continuous { palette, range, values: disp } => {
                    assert!(!palette.is_empty());
                    assert!(
                        range[0] < range[1] && (range[0] + 0.0004).abs() < 1e-6 && (range[1] - 0.0004).abs() < 1e-6
                    );
                    assert_eq!(disp.len(), values.len());
                    assert_eq!(disp[10], 0.0, "NO_DATA NaN point must be sanitized to 0.0");
                    assert_eq!(disp[11], 0.0, "NO_DATA valid-float point must be sanitized to 0.0");
                    assert!((disp[5] - 0.0).abs() < 1e-9);
                }
                other => panic!("expected Material::Continuous, got {other:?}"),
            }
        } else {
            let (c1, m1) = lut.stepped(shown, &positions).unwrap();
            let (c2, _) = lut.stepped(shown, &positions).unwrap();
            assert_eq!(c1.points.len(), values.len());
            for (i, (a, b)) in c1.points.iter().zip(c2.points.iter()).enumerate() {
                assert_eq!(a.0, b.0);
                let packed_bin = (a.0[2] & 0xFFFF) as u16;
                if i >= 10 {
                    // Palette layout: [0..5] bins, [5] low-clamp, [6] high-clamp, [7] NO_DATA neutral.
                    assert_eq!(packed_bin, 7, "NO_DATA point {i} must map to no-data swatch index 7 (count + 2)");
                } else {
                    assert_eq!(packed_bin, shown.bins[i], "packed bin mismatch at point {i}");
                }
            }
            match m1 {
                fid_render::lod::attr::Material::Stepped(pal) => {
                    assert_eq!(pal.as_slice(), lut.swatches(), "stepped material palette must equal lut.swatches()");
                    assert_eq!(pal.len(), 8);
                    assert_eq!(pal[7], pal[2], "NO_DATA swatch must equal neutral mid swatch");
                }
                other => panic!("expected Material::Stepped, got {other:?}"),
            }
        }
    }
}

struct MockCatalog(BTreeSet<Uuid>);
impl SourceCatalog for MockCatalog {
    fn resolve(&self, source: &SourceRef) -> Option<(ElementRef, String)> {
        if let SourceRef::Id(id) = source {
            self.0.contains(id).then(|| (*id, TYPE_COMPARISON_POINT.to_string()))
        } else {
            None
        }
    }
}

#[test]
fn label_set_high_cardinality_crud_and_canonical_roundtrip() {
    let n = 120u128;
    let ids: Vec<Uuid> = (1..=n).map(Uuid::from_u128).collect();
    let catalog = MockCatalog(ids.iter().copied().collect());
    let namespace = Uuid::from_u128(0xFEED);
    let set_id = Uuid::from_u128(0xABCD);
    let mut set = LabelSet::empty(set_id);
    let mut obs = live_source();
    let tpl = Template::new(vec![Field::Name, Field::Deviation, Field::Status]).unwrap();
    let tpl_edit = Template::new(vec![Field::Name, Field::Status]).unwrap();
    let vk = ViewKey::new("iso").unwrap();

    // Add 120 labels via W2 event pipeline.
    let mut label_ids = Vec::with_capacity(ids.len());
    for &el in &ids {
        let out = add_label(
            &set,
            &catalog,
            &AddLabelParams { set: Some(set_id), source: SourceRef::Id(el), template: tpl.clone() },
            namespace,
            &mut obs,
        )
        .unwrap();
        set.apply_event(&out.event).unwrap();
        assert_eq!(set.digest().unwrap(), out.result.label_set_digest);
        label_ids.push(out.result.label);
    }
    assert_eq!(set.len(), ids.len());

    // Place & edit every 3rd label, remove every 5th label.
    for (i, &lid) in label_ids.iter().enumerate() {
        if i % 3 == 0 {
            let x = ((i % 90) as f64 + 1.0) / 100.0;
            set.set_unpinned_placement(lid, vk.clone(), x, 0.25).unwrap();
            let out = edit_label(
                &set,
                &EditLabelParams {
                    label: lid,
                    template: Some(tpl_edit.clone()),
                    pinned: Some(true),
                    view: Some(vk.clone()),
                    at: Some((x, 0.55)),
                },
            )
            .unwrap();
            set.apply_event(&out.event).unwrap();
            assert_eq!(set.digest().unwrap(), out.result.label_set_digest);
        }
    }
    let mut removed = 0usize;
    for (i, &lid) in label_ids.iter().enumerate() {
        if i % 5 == 0 {
            let out = remove_label(&set, &RemoveLabelParams { label: lid }).unwrap();
            set.apply_event(&out.event).unwrap();
            assert_eq!(set.digest().unwrap(), out.result.label_set_digest);
            removed += 1;
        }
    }
    assert_eq!(set.len(), ids.len() - removed);

    // Canonical JSON round-trip & digest exactness.
    let val = set.to_value();
    let roundtrip = LabelSet::from_value(&val).unwrap();
    assert_eq!(set, roundtrip);
    assert_eq!(set.digest().unwrap(), roundtrip.digest().unwrap());
    assert_eq!(set.to_canonical_bytes().unwrap(), roundtrip.to_canonical_bytes().unwrap());
}

#[test]
fn status_palette_locked_and_cvd_delta_e_are_stable() {
    let p = Palette::locked();
    assert!(p.violation(&PaletteGuardConfig::default()).is_none(), "locked palette must have zero CVD violations");
    let visions = [Vision::Normal, Vision::Protanopia, Vision::Deuteranopia, Vision::Tritanopia];
    for t in Theme::ALL {
        let c_ok = p.colour(Slot::State(DisplayState::Conforms), t);
        let c_bad = p.colour(Slot::State(DisplayState::Nonconforms), t);
        for v in visions {
            let de1 = delta_e2000_under(v, c_ok, c_bad);
            let de2 = delta_e2000_under(v, c_ok, c_bad);
            assert_eq!(de1.to_bits(), de2.to_bits());
            assert!(de1 >= 15.0, "expected strong CVD separation in {t:?}/{v:?}, got {de1}");
        }
    }
}
