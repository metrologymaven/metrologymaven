#![allow(clippy::unwrap_used)]
use fid_overlay::cmap::{
    rebin::{State, Viewport},
    spec::*,
};
use fid_scan_cmp::{
    band::{Error as BinError, ScalarField},
    DevStatus,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeSet;

struct TestDispatch<'a>(ScalarField<'a>);
impl fid_overlay::cmap::rebin::Command for TestDispatch<'_> {
    fn compare_surface_bin(
        &self,
        field: &str,
        expected: Digest,
        bands: &fid_scan_cmp::band::BandSet,
        cancel: &dyn Fn() -> bool,
    ) -> std::result::Result<fid_scan_cmp::band::Binned, BinError> {
        assert_eq!(field, "dev1");
        assert_eq!(expected, self.0.digest);
        fid_scan_cmp::band::surface_bin_cancellable(self.0, bands, None, cancel)
    }
}

const FIVE: &str = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
fn maps() -> Maps {
    Maps::new(
        Uuid::from_u128(23),
        BTreeSet::from(["dev1".into()]),
        Catalogue::shipped(Resolution::FiveStepCvd).unwrap(),
    )
}
fn spec(edge: &str) -> ColorMapSpec {
    let mut project = maps();
    project.set_colormap_json("dev1", FIVE.replace("0.0005", edge).as_bytes()).unwrap();
    project.get("dev1").unwrap().clone()
}
#[test]
fn exact_digest_and_replay() {
    let mut project = maps();
    let entry = project
        .invoke_cli("view", "set-colormap", &["--field", "dev1", "--spec", "cmap-5bin.json", "--json"], |path| {
            assert_eq!(path, "cmap-5bin.json");
            Ok(FIVE.as_bytes().to_vec())
        })
        .unwrap();
    assert_eq!(entry.digest.hex(), "a123da03437664c397d96359588722d69ce9c82842af8c411c11b8125a2bce43");
    let b = to_band_set(project.get("dev1").unwrap()).unwrap();
    assert_eq!(b.digest().hex(), "2adb4805322eca0bf3d9a6fe4b38f443ff97b724a0bd73434a6f9d3afee5c2ac");
    assert_eq!(project.journal(), std::slice::from_ref(&entry));
    let mut restored = maps();
    restored.replay(&entry).unwrap();
    assert_eq!(restored.journal(), project.journal());
    let mut other = maps();
    assert_eq!(
        other.invoke_mcp("view_set_colormap", format!(r#"{{"field":"dev1","spec":{FIVE}}}"#).as_bytes()).unwrap(),
        entry
    );
}
#[test]
fn rejects_invalid_entries_before_mutation() {
    let mut project = maps();
    for (old, new, err) in [
        ("0.0005", "0.0002", Error::NonMonotonicEdges),
        ("pal.step.cvd", "pal.unknown", Error::UnknownPalette),
        ("mm", "rad", Error::BadUnit),
        ("0.0005\"", "0.0005\", \"0.0008\"", Error::NonMonotonicEdges),
        ("\"0.0002\", ", "", Error::PaletteStepMismatch),
    ] {
        assert_eq!(project.set_colormap_json("dev1", FIVE.replace(old, new).as_bytes()), Err(err));
    }
    assert!(project.journal().is_empty());
}
#[test]
fn late_result_cache_and_failure() {
    let points = (-5000..5000).map(|i| i as f64 / 1e7).collect::<Vec<_>>();
    let f = ScalarField {
        digest: Digest::from_bytes([1; 32]),
        values: &points,
        status: &[DevStatus::Valid; 10000],
        weights: None,
    };
    let mut v = Viewport::default();
    let (a, b, c) = (spec("0.0005"), spec("0.0004"), spec("0.0003"));
    let first = v.change(f.digest, &a).unwrap().unwrap();
    let saved = first.run(&TestDispatch(f), &|| false).unwrap();
    assert!(v.complete(first, Ok(saved.clone())));
    let late = v.change(f.digest, &b).unwrap().unwrap();
    let superseded = late.run(&TestDispatch(f), &|| false);
    let latest = v.change(f.digest, &c).unwrap().unwrap();
    assert!(late.cancelled());
    assert_eq!(late.run(&TestDispatch(f), &|| false), Err(BinError::Cancelled));
    assert_eq!(v.state(), State::Updating(None));
    assert_eq!(v.shown(), Some(&saved));
    let newer = latest.run(&TestDispatch(f), &|| false).unwrap();
    assert_ne!(newer.bins, saved.bins);
    assert!(v.complete(latest, Ok(newer.clone())));
    assert!(!v.complete(late, superseded));
    assert_eq!(v.shown(), Some(&newer));
    let stale = v.change(f.digest, &b).unwrap().unwrap();
    assert!(!v.complete(stale, Ok(saved.clone())));
    assert_eq!(v.shown(), Some(&newer));
    assert_eq!(v.state(), State::Updating(Some(BinError::Stale)));
    let bad = v.change(f.digest, &b).unwrap().unwrap();
    assert!(v.complete(bad, Err(BinError::BadBandSet)));
    assert_eq!(v.state(), State::Updating(Some(BinError::BadBandSet)));
    assert_eq!(v.shown(), Some(&newer));
    assert!(v.change(f.digest, &a).unwrap().is_none());
    assert_eq!(v.state(), State::Ready);
    assert_eq!(v.shown(), Some(&saved));
    for i in 2..=9 {
        let field = ScalarField { digest: Digest::from_bytes([i; 32]), ..f };
        let r = v.change(field.digest, &a).unwrap().unwrap();
        let result = r.run(&TestDispatch(field), &|| false);
        assert!(v.complete(r, result));
    }
    assert!(v.change(f.digest, &a).unwrap().is_some());
}

#[test]
fn native_steps_and_type_registry() {
    let mut registry = fid_project::ElementTypeRegistry::new();
    register(&mut registry).unwrap();
    assert!(registry.get("view.color_map_spec").is_some());
    let catalogue = Catalogue::shipped(Resolution::Native).unwrap();
    let cvd = Palette { id: "pal.step.cvd".into(), version: 1 };
    assert_eq!(catalogue.colours(&cvd).unwrap().len(), 9);
    let mut project = Maps::new(Uuid::from_u128(23), BTreeSet::from(["dev1".into()]), catalogue);
    assert_eq!(project.set_colormap_json("dev1", FIVE.as_bytes()), Err(Error::PaletteStepMismatch));
}
