//! ECO.APPS.MANIFEST.COMPOSE. Every fixture is validated before composition.

use fid_app_manifest::compose::{canonical_bytes, compose, AppStatus, Composed, Conflict};
use fid_app_manifest::{load_manifest, validate, AppManifest, Catalogues, RegistryView};
use fid_canon::CValue;
use fid_registry::Catalogue;
use fid_store::settings::SettingsRegistry;
use fid_types::SideEffect;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Selection = Result<Composed, Vec<Conflict>>;

fn fixtures(names: &[&str]) -> TestResult<(Catalogues, Vec<AppManifest>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest");
    let mut catalogues = Catalogues::from_dir(&root, Some(&root.join("seeds"))).map_err(|e| format!("{e:?}"))?;
    // This fixture catalogue declares units.length as well as the two settings in AC-1.
    let quantities = Catalogue::geo_frame().map_err(|e| format!("{e:?}"))?;
    let dir = root.join("compose");
    catalogues.settings = SettingsRegistry::from_manifest(&std::fs::read(dir.join("settings.json"))?, &quantities)
        .map_err(|e| format!("{e:?}"))?;
    let mut inputs = Vec::new();
    for name in names {
        let loaded =
            load_manifest(&dir.join(format!("{name}.toml")), &catalogues).map_err(|e| format!("{name}: {e:?}"))?;
        inputs.push(loaded.manifest().clone());
    }
    Ok((catalogues, inputs))
}

fn conflict(code: &'static str, key: &str, values: &[(&str, &str)]) -> Conflict {
    Conflict {
        code,
        key: key.to_owned(),
        values: values.iter().map(|&(id, value)| (id.to_owned(), value.to_owned())).collect(),
    }
}

#[test]
fn ac1_unions_deduplicate_and_preserve_each_apps_status() -> TestResult {
    let (c, mut inputs) = fixtures(&["report", "inspect"])?;
    let result = compose(&inputs, &c.registry);
    inputs.reverse();
    assert_eq!(result, compose(&inputs, &c.registry));
    let selection = result.map_err(|e| format!("{e:?}"))?;
    assert_eq!(selection.namespaces, BTreeSet::from(["project", "report", "view"].map(String::from)));
    assert_eq!(
        selection.panels,
        BTreeSet::from(["report.preview", "report.outline", "view.viewport"].map(String::from))
    );
    assert_eq!(
        selection.templates,
        BTreeSet::from([
            "0193a5b0-7c1e-7d2a-9f00-3b5c6d7e8f90".to_owned(),
            "0193a5b0-7c1e-7d2a-9f00-3b5c6d7e8f91".to_owned(),
        ])
    );
    assert_eq!(selection.forbidden_classes, BTreeSet::from([SideEffect::M1, SideEffect::S1]));
    assert_eq!(selection.layout, "report.default");
    assert_eq!(
        selection.defaults,
        BTreeMap::from([
            ("report.decimal_places".into(), CValue::Num(3.0)),
            ("ui.show_tips".into(), CValue::Bool(false)),
        ])
    );
    assert_eq!(selection.apps.len(), 2);
    for m in inputs {
        assert_eq!(
            selection.apps.get(&m.id),
            Some(&AppStatus { status: m.status, status_scope: m.status_scope, known_gaps: m.known_gaps })
        );
    }
    Ok(())
}

#[test]
fn ac2_disagreeing_defaults_identify_both_values() -> TestResult {
    let (c, inputs) = fixtures(&["clash-a", "clash-b"])?;
    assert_eq!(
        compose(&inputs, &c.registry),
        Err(vec![conflict("COMPOSE-DEFAULT", "units.length", &[("report", r#""mm""#), ("inspect", r#""in""#)]),])
    );
    Ok(())
}

#[test]
fn ac3_individually_permitted_selections_can_conflict_in_the_union() -> TestResult {
    let (c, inputs) = fixtures(&["report", "probe"])?;
    assert_eq!(
        compose(&inputs, &c.registry),
        Err(vec![conflict(
            "COMPOSE-FORBIDDEN",
            "cmm.run_program@1",
            &[("probe", "enables cmm"), ("report", "forbids M1")]
        ),])
    );
    Ok(())
}

#[test]
fn every_contributor_is_named_even_when_two_agree() -> TestResult {
    let (c, inputs) = fixtures(&["network", "clash-a", "clash-b"])?;
    assert_eq!(
        compose(&inputs, &c.registry),
        Err(vec![
            conflict(
                "COMPOSE-DEFAULT",
                "units.length",
                &[("report", r#""mm""#), ("network", r#""mm""#), ("inspect", r#""in""#)]
            ),
            conflict(
                "COMPOSE-LAYOUT",
                "layout",
                &[("report", "report.default"), ("inspect", "report.default"), ("network", "inspect.default")]
            ),
        ])
    );
    Ok(())
}

#[test]
fn duplicate_ids_are_sorted_and_reported_before_other_conflicts() -> TestResult {
    let (c, mut inputs) = fixtures(&["report", "clash-a", "inspect", "clash-b", "probe"])?;
    let expected = Err(vec![conflict("COMPOSE-DUP-ID", "inspect", &[]), conflict("COMPOSE-DUP-ID", "report", &[])]);
    assert_eq!(compose(&inputs, &c.registry), expected);
    inputs.reverse();
    assert_eq!(compose(&inputs, &c.registry), expected);
    Ok(())
}

fn permutations(
    inputs: &mut [AppManifest],
    index: usize,
    registry: &RegistryView,
    expected: &Selection,
    bytes: &[u8],
) -> TestResult<usize> {
    if index == inputs.len() {
        let result = compose(inputs, registry);
        assert_eq!(&result, expected);
        assert_eq!(canonical_bytes(&result)?, bytes);
        return Ok(1);
    }
    let mut count = 0;
    for i in index..inputs.len() {
        inputs.swap(index, i);
        count += permutations(inputs, index + 1, registry, expected, bytes)?;
        inputs.swap(index, i);
    }
    Ok(count)
}

#[test]
fn ac4_every_permutation_of_200_seeded_sets_is_byte_identical() -> TestResult {
    let (c, pool) = fixtures(&["report", "inspect", "probe", "network", "clash-a", "clash-b"])?;
    // xorshift32 uses the same sequence on every target. Choose one variant per app,
    // then vary the valid decimal setting to exercise agreements and conflicts.
    let mut seed = 0x5e71_09adu32;
    let mut draw = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut sizes = BTreeSet::new();
    let mut successes = 0;
    for _ in 0..200 {
        let n = usize::try_from(2 + draw() % 3)?;
        sizes.insert(n);
        let mut choices = pool.clone();
        let mut inputs = Vec::new();
        for _ in 0..n {
            let index = usize::try_from(draw() % u32::try_from(choices.len())?)?;
            let mut selected = choices.swap_remove(index);
            choices.retain(|other| other.id != selected.id);
            if draw() & 1 == 0 {
                selected.defaults.insert("report.decimal_places".into(), CValue::Num(f64::from(draw() % 10)));
            }
            assert!(validate(&selected, &c).is_empty());
            inputs.push(selected);
        }
        let expected = compose(&inputs, &c.registry);
        successes += usize::from(expected.is_ok());
        let bytes = canonical_bytes(&expected)?;
        assert_eq!(bytes, fid_canon::to_canonical_bytes(&fid_canon::parse(&bytes)?)?);
        let count = permutations(&mut inputs, 0, &c.registry, &expected, &bytes)?;
        assert_eq!(count, (1..=n).product::<usize>());
    }
    assert_eq!(sizes, BTreeSet::from([2, 3, 4]));
    assert!(successes > 0 && successes < 200);
    Ok(())
}
