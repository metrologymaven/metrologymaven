//! The registry build step over the crates on main (spec node CORE.REG.MAN, Design "Build
//! step" and "Quantity catalogue"). Expected errors and the merged catalogue are hand-labelled
//! from the `fid-jobs` schemas and fragment (`crates/fid-jobs/src/commands.rs`: `timeout` is
//! `x-quantity: "time"`, `progress` is `x-quantity: "dimensionless"`), the dimensionless
//! coefficient in `fid-stats-cmd` and the GEO.FRAME catalogue fixture.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_registry::manifest::{check_manifest, invoke_mcp, sees, Audience, ManifestError, MCP_SHOW, SHOW_MANIFEST};
use fid_registry::{Catalogue, CommandDef, DefError, QuantityCatalogue, RuleCode};
use fid_registry_build::{
    build, build_workspace, declarations, manifest_in_force, merge_catalogues, settings, workspace_catalogue,
    workspace_settings, BuildError, QuantitySource, SettingsSource, Source, QUANTITY_SOURCES, SETTINGS_SOURCES,
    SOURCES,
};
use std::collections::BTreeSet;

fn geo() -> Catalogue {
    Catalogue::geo_frame().unwrap()
}

fn errors(e: BuildError) -> Vec<(String, RuleCode, Option<String>)> {
    match e {
        BuildError::Manifest(ManifestError::DeclarationsInvalid(v)) => {
            v.into_iter().map(|e| (e.command, e.rule, e.field)).collect()
        }
        other => panic!("unexpected {other}"),
    }
}

fn unknown(cmd: &str, field: &str) -> (String, RuleCode, Option<String>) {
    (cmd.to_string(), RuleCode::UnknownQuantity, Some(field.to_string()))
}

#[test]
fn sources_are_sorted_unique_and_each_declares_commands() {
    let names: Vec<_> = SOURCES.iter().map(|s| s.krate).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(names, sorted);
    for s in SOURCES {
        assert!(!(s.defs)().unwrap().is_empty(), "{}", s.krate);
    }
    let names: Vec<_> = QUANTITY_SOURCES.iter().map(|s| s.krate).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(names, sorted);
}

/// The merged workspace catalogue, typed by hand: the GEO.FRAME.UNITS catalogue fixture
/// (`fixtures/core/reg/def/schema/catalogue/geo_frame_units.json`) plus square metres and fid-jobs'
/// `dimensionless` (unit `1`) and `time` (`s`, `h` = 3600, `min` = 60, `ms` = 1/1000).
const WORKSPACE_CATALOGUE: &str = include_str!("../../../fixtures/core/reg/def/schema/catalogue/workspace_units.json");

/// The quantity-catalogue gap is closed: the workspace exports against GEO.FRAME plus the
/// domain fragments, and the manifest carries the merged catalogue's digest.
#[test]
fn workspace_builds_against_the_merged_catalogue() {
    let merged = workspace_catalogue().unwrap();
    assert_eq!(merged, Catalogue::from_json(WORKSPACE_CATALOGUE.as_bytes()).unwrap());
    assert_eq!(merged.kind_names(), ["angle", "area", "dimensionless", "length", "time"]);
    assert_ne!(merged.digest(), geo().digest());
    let export = build_workspace(&merged).unwrap();
    // Include geometry in the order-invariance check even though its directions
    // require the dimensionless unit from the workspace fragment.
    let mut reversed = SOURCES;
    reversed.reverse();
    assert_eq!(export, build(&reversed, &merged).unwrap());
    assert_eq!(check_manifest(&export.bytes, &merged).unwrap(), export.digest);
    let CValue::Obj(top) = parse(&export.bytes).unwrap() else { panic!() };
    assert_eq!(top.get("quantity_catalogue_digest"), Some(&CValue::Str(merged.digest().to_string())));
    let n: usize = SOURCES.iter().map(|s| (s.defs)().unwrap().len()).sum();
    assert_eq!(export.definitions.len(), n);
    assert!(manifest_in_force(merged).is_ok());
}

/// Fail-closed: without the domain fragments the kinds stay unknown, as typed VAL errors.
#[test]
fn geo_frame_alone_still_refuses_the_domain_kinds() {
    let mut expected = vec![
        unknown("align.compare_alignments", "/result_schema/properties/scale_ratio/x-quantity"),
        unknown("align.create_frame", "/params_schema/properties/rotation/items/items/x-quantity"),
        unknown("align.run_321", "/params_schema/properties/primary_direction/items/x-quantity"),
        unknown("align.run_321", "/params_schema/properties/secondary_direction/items/x-quantity"),
        unknown("align.run_bestfit", "/params_schema/properties/max_excluded_fraction/x-quantity"),
        unknown("align.run_bestfit", "/params_schema/properties/objective_rel_tol/x-quantity"),
        unknown("align.run_bestfit", "/params_schema/properties/outlier_robust/x-quantity"),
        unknown("align.run_bestfit", "/params_schema/properties/outlier_sigma/x-quantity"),
        unknown("align.run_bestfit", "/params_schema/properties/weights/items/x-quantity"),
        unknown("align.run_bestfit_features", "/params_schema/properties/objective_rel_tol/x-quantity"),
        unknown("align.run_bestfit_features", "/params_schema/properties/pairs/items/properties/weight/x-quantity"),
        unknown("align.run_elements", "/params_schema/properties/objective_rel_tol/x-quantity"),
        unknown("align.run_elements", "/params_schema/properties/pairs/items/properties/weight/x-quantity"),
        unknown("align.run_point_pairs", "/params_schema/properties/pairs/items/properties/weight/x-quantity"),
        unknown("align.run_point_pairs", "/result_schema/properties/scale/x-quantity"),
        unknown("align.run_point_pairs", "/result_schema/properties/scale_ppm/x-quantity"),
        unknown("align.run_321_iterative", "/params_schema/properties/primary/items/properties/direction/items/x-quantity"),
        unknown("align.run_321_iterative", "/params_schema/properties/secondary/items/properties/direction/items/x-quantity"),
        unknown("align.run_321_iterative", "/params_schema/properties/tertiary/items/properties/direction/items/x-quantity"),
        unknown("align.run_rps_vector", "/params_schema/properties/points/items/properties/vector/items/x-quantity"),
        unknown("align.run_prealign", "/params_schema/properties/symmetry/properties/axis/items/x-quantity"),
        unknown("align.run_prealign", "/params_schema/properties/up/items/x-quantity"),
        unknown("compare.surface_actual", "/params_schema/properties/min_valid_normal_fraction/x-quantity"),
        unknown("compare.edge_create_points", "/params_schema/properties/stations/items/x-quantity"),
        unknown("compare.point_create", "/params_schema/properties/direction/items/x-quantity"),
        unknown("compare.point_create", "/params_schema/properties/uv/items/x-quantity"),
        unknown("compare.thickness_create_points", "/params_schema/properties/indices/items/x-quantity"),
        unknown("cloud.estimate_normals", "/params_schema/properties/rank_threshold/x-quantity"),
        unknown("cloud.register_global", "/params_schema/properties/min_overlap/x-quantity"),
        unknown("cloud.register_pair", "/params_schema/properties/rotation/items/x-quantity"),
        unknown("cloud.remove_outliers", "/params_schema/properties/multiplier/x-quantity"),
        unknown("cloud.subsample_random", "/params_schema/properties/fraction/x-quantity"),
        unknown("mesh.clip_box", "/params_schema/properties/rotation/items/x-quantity"),
        unknown("mesh.clip_halfspace", "/params_schema/properties/normal/items/x-quantity"),
        unknown("mesh.cut_curve", "/params_schema/properties/direction/items/x-quantity"),
        unknown("mesh.cut_plane", "/params_schema/properties/normal/items/x-quantity"),
        unknown("mesh.select_visible", "/params_schema/properties/direction/items/x-quantity"),
        unknown("mesh.polygonize_cloud", "/params_schema/properties/max_invalid_normal_fraction/x-quantity"),
        unknown("mesh.polygonize_scans", "/params_schema/properties/max_invalid_normal_fraction/x-quantity"),
        unknown("mesh.smooth", "/params_schema/properties/lambda/x-quantity"),
        unknown("mesh.smooth", "/params_schema/properties/mu/x-quantity"),
        unknown("geo.evaluate_curve", "/params_schema/properties/params/items/x-quantity"),
        unknown("geo.evaluate_surface", "/params_schema/properties/params/items/items/x-quantity"),
        unknown("geo.evaluate_surface", "/result_schema/properties/results/items/properties/curvature/oneOf/0/properties/d1/oneOf/0/items/properties/hex/x-quantity"),
        unknown("geo.evaluate_surface", "/result_schema/properties/results/items/properties/curvature/oneOf/0/properties/d2/oneOf/0/items/properties/hex/x-quantity"),
        unknown("geo.evaluate_surface", "/result_schema/properties/results/items/properties/normal/oneOf/0/items/properties/hex/x-quantity"),
        unknown("geo.project_points", "/params_schema/properties/direction/items/x-quantity"),
        unknown(
            "geo.query_selection",
            "/params_schema/$defs/expression/properties/attr_range/properties/max/x-quantity",
        ),
        unknown(
            "geo.query_selection",
            "/params_schema/$defs/expression/properties/attr_range/properties/min/x-quantity",
        ),
        unknown(
            "geo.query_selection",
            "/params_schema/$defs/expression/properties/normal_cone/properties/axis/items/x-quantity",
        ),
        unknown("job.cancel_job", "/result_schema/properties/progress/x-quantity"),
        unknown("job.list_jobs", "/result_schema/properties/jobs/items/properties/progress/x-quantity"),
        unknown("job.show_status", "/result_schema/properties/progress/x-quantity"),
        unknown("job.wait_job", "/params_schema/properties/timeout/x-quantity"),
        unknown("job.wait_job", "/result_schema/properties/progress/x-quantity"),
        unknown(
            "project.show_value",
            "/result_schema/properties/value/anyOf/1/properties/tangent/anyOf/1/properties/objective/x-quantity",
        ),
        unknown("unc.compute_stack", "/result_schema/properties/dimensions/items/properties/variance_part/x-quantity"),
        unknown(
            "unc.compute_stack",
            "/result_schema/properties/dimensions/items/properties/worst_case_part/x-quantity",
        ),
        unknown("unc.compute_stack", "/result_schema/properties/outside/x-quantity"),
        unknown("unc.compute_stack", "/result_schema/properties/outside_at_least/x-quantity"),
        unknown("unc.compute_stack", "/result_schema/properties/outside_at_most/x-quantity"),
        unknown("unc.compute_stack", "/result_schema/properties/outside_u/x-quantity"),
        unknown("unc.derive_angle_model", "/params_schema/properties/correlation/x-quantity"),
        unknown("unc.derive_circle_model", "/result_schema/properties/factor/x-quantity"),
        unknown("unc.derive_distance_model", "/params_schema/properties/correlation/x-quantity"),
        unknown("unc.derive_place_model", "/params_schema/properties/normal/items/x-quantity"),
        unknown("view.edit_label", "/params_schema/properties/at/items/x-quantity"),
        unknown("view.pick_point", "/result_schema/properties/uv/items/x-quantity"),
        unknown("view.resolve_lasso", "/params_schema/properties/polygon/items/items/x-quantity"),
        unknown("view.resolve_lasso", "/params_schema/properties/radius/x-quantity"),
        unknown("stats.compare_parts", "/result_schema/$defs/coefficient/x-quantity"),
        unknown("stats.compare_reference", "/result_schema/$defs/coefficient/x-quantity"),
        unknown("stats.compute_capability", "/result_schema/$defs/coefficient/x-quantity"),
        unknown("stats.compute_limits", "/result_schema/$defs/coefficient/x-quantity"),
        unknown("stats.compute_summary", "/result_schema/$defs/coefficient/x-quantity"),
        unknown("stats.step_dataset", "/result_schema/$defs/coefficient/x-quantity"),
    ];
    expected.sort();
    let (features, mut got): (Vec<_>, Vec<_>) = errors(build_workspace(&geo()).unwrap_err())
        .into_iter()
        .partition(|(c, _, _)| ["fit.", "construct.", "gdt.", "check."].iter().any(|d| c.starts_with(d)));
    assert!(!features.is_empty() && features.iter().all(|(_, r, _)| *r == RuleCode::UnknownQuantity), "{features:?}");
    got.sort();
    assert_eq!(got, expected);
    assert_eq!(manifest_in_force(geo()).unwrap_err().code(), "declarations_invalid");
}

fn time_hours() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"s","kind":"time","units":[{"den":"1","num":"3600","pi":false,"symbol":"h"},{"den":"1","num":"1","pi":false,"symbol":"s"}]}]}"#
}

fn temperature() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"K","kind":"temperature","units":[{"den":"1","num":"1","pi":false,"symbol":"K"}]}]}"#
}

fn length_again() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"m","kind":"length","units":[{"den":"100","num":"1","pi":false,"symbol":"cm"},{"den":"1250","num":"381","pi":false,"symbol":"ft"},{"den":"5000","num":"127","pi":false,"symbol":"in"},{"den":"1","num":"1","pi":false,"symbol":"m"},{"den":"1000","num":"1","pi":false,"symbol":"mm"},{"den":"1000000000","num":"1","pi":false,"symbol":"nm"},{"den":"5000000","num":"127","pi":false,"symbol":"thou"},{"den":"1000000","num":"1","pi":false,"symbol":"um"}]}]}"#
}

fn angle_turn() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"rad","kind":"angle","units":[{"den":"1","num":"1","pi":false,"symbol":"rad"},{"den":"1","num":"2","pi":true,"symbol":"turn"}]}]}"#
}

fn seconds_as_other_kind() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"s","kind":"duration","units":[{"den":"1","num":"1","pi":false,"symbol":"s"}]}]}"#
}

fn unsorted() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"s","kind":"time","units":[{"den":"1","num":"1","pi":false,"symbol":"s"}]},{"canonical":"K","kind":"temperature","units":[{"den":"1","num":"1","pi":false,"symbol":"K"}]}]}"#
}

fn src(krate: &'static str, kinds: fn() -> &'static str) -> QuantitySource {
    QuantitySource { krate, kinds }
}

#[test]
fn a_kind_defined_differently_by_two_crates_is_refused() {
    let jobs = QUANTITY_SOURCES.iter().find(|s| s.krate == "fid-jobs").copied().unwrap();
    let err = merge_catalogues(&[jobs, src("fid-other", time_hours)]).unwrap_err();
    assert_eq!(err, BuildError::KindConflict { kind: "time".into(), first: "fid-jobs", second: "fid-other" });
    assert_eq!(err.code(), "quantity_kind_conflict");
    let CValue::Obj(o) = err.to_value() else { panic!() };
    assert_eq!(
        o.get("crates"),
        Some(&CValue::Arr(vec![CValue::Str("fid-jobs".into()), CValue::Str("fid-other".into())]))
    );
    // The same definition from a second crate is accepted once and changes nothing.
    let mut duplicate = QUANTITY_SOURCES.to_vec();
    duplicate.push(src("fid-other", fid_jobs::quantity_catalogue));
    let twice = merge_catalogues(&duplicate).unwrap();
    assert_eq!(twice, workspace_catalogue().unwrap());
}

#[test]
fn a_redefined_geo_kind_is_refused() {
    // Even identical to GEO.FRAME's `length`: GEO kinds are locked.
    for (f, kind) in [(length_again as fn() -> &'static str, "length"), (angle_turn, "angle")] {
        let err = merge_catalogues(&[src("fid-geo-copy", f)]).unwrap_err();
        assert_eq!(err, BuildError::GeoKindRedefined { krate: "fid-geo-copy", kind: kind.into() });
        assert_eq!(err.code(), "geo_kind_redefined");
    }
}

#[test]
fn a_fragment_the_catalogue_refuses_names_its_crate() {
    let err = merge_catalogues(&[
        QUANTITY_SOURCES.iter().find(|s| s.krate == "fid-jobs").copied().unwrap(),
        src("fid-dur", seconds_as_other_kind),
    ])
    .unwrap_err();
    assert_eq!(err, BuildError::Catalogue { krate: "fid-dur", catalogue_code: "bad_catalogue" });
    assert_eq!(err.code(), "catalogue_invalid");
    let err = merge_catalogues(&[src("fid-unsorted", unsorted)]).unwrap_err();
    assert_eq!(err, BuildError::Catalogue { krate: "fid-unsorted", catalogue_code: "bad_catalogue" });
}

/// The fixed crate order gives one digest; non-conflicting fragments in any order give the
/// same catalogue, because it is sorted by kind name.
#[test]
fn merge_order_gives_a_stable_digest() {
    let a = workspace_catalogue().unwrap();
    let b = workspace_catalogue().unwrap();
    assert_eq!(a.digest(), b.digest());
    let forward = merge_catalogues(&[
        QUANTITY_SOURCES.iter().find(|s| s.krate == "fid-jobs").copied().unwrap(),
        src("fid-temp", temperature),
    ])
    .unwrap();
    let backward = merge_catalogues(&[
        src("fid-temp", temperature),
        QUANTITY_SOURCES.iter().find(|s| s.krate == "fid-jobs").copied().unwrap(),
    ])
    .unwrap();
    assert_eq!(forward, backward);
    assert_eq!(forward.kind_names(), ["angle", "dimensionless", "length", "temperature", "time"]);
    assert_ne!(forward.digest(), a.digest());
    assert_eq!(merge_catalogues(&[]).unwrap(), geo());
}

fn time_h_3601() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"s","kind":"time","units":[{"den":"1","num":"3601","pi":false,"symbol":"h"},{"den":"1","num":"60","pi":false,"symbol":"min"},{"den":"1000","num":"1","pi":false,"symbol":"ms"},{"den":"1","num":"1","pi":false,"symbol":"s"}]}]}"#
}

fn time_in_ms() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"ms","kind":"time","units":[{"den":"1","num":"3600000","pi":false,"symbol":"h"},{"den":"1","num":"60000","pi":false,"symbol":"min"},{"den":"1","num":"1","pi":false,"symbol":"ms"},{"den":"1","num":"1000","pi":false,"symbol":"s"}]}]}"#
}

fn with_pi_hex() -> &'static str {
    r#"{"format":"fid-quantity-kinds/1","kinds":[{"canonical":"K","kind":"temperature","units":[{"den":"1","num":"1","pi":false,"symbol":"K"}]}],"pi_hex":"c90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22"}"#
}

/// Same units and symbols, one SI factor differs (h = 3601 s); or the same kind with
/// another canonical unit: both are a different definition.
#[test]
fn one_differing_factor_or_canonical_unit_is_a_conflict() {
    for f in [time_h_3601 as fn() -> &'static str, time_in_ms] {
        let err = merge_catalogues(&[
            QUANTITY_SOURCES.iter().find(|s| s.krate == "fid-jobs").copied().unwrap(),
            src("fid-other", f),
        ])
        .unwrap_err();
        assert_eq!(err, BuildError::KindConflict { kind: "time".into(), first: "fid-jobs", second: "fid-other" });
    }
}

#[test]
fn a_fragment_carrying_pi_hex_is_refused() {
    let err = merge_catalogues(&[src("fid-pi", with_pi_hex)]).unwrap_err();
    assert_eq!(err, BuildError::Catalogue { krate: "fid-pi", catalogue_code: "bad_catalogue" });
}

/// The merged workspace catalogue's digest, pinned: SHA-256 of `WORKSPACE_CATALOGUE`,
/// computed independently over canonical JSON, including the area fragment.
#[test]
fn the_workspace_catalogue_digest_is_pinned() {
    assert_eq!(
        workspace_catalogue().unwrap().digest().to_string(),
        "sha256:3d0368f9f01215fdc1651c7cba38581cdc2433c2d82085431198ca0b5eb45eec"
    );
}

#[test]
fn all_crates_export_deterministically_and_check() {
    let catalogue = workspace_catalogue().unwrap();
    let a = build(&SOURCES, &catalogue).unwrap();
    let mut reversed = SOURCES;
    reversed.reverse();
    let b = build(&reversed, &catalogue).unwrap();
    assert_eq!(a, b);
    assert_eq!(check_manifest(&a.bytes, &catalogue).unwrap(), a.digest);
    let n: usize = SOURCES.iter().map(|s| (s.defs)().unwrap().len()).sum();
    assert_eq!(a.definitions.len(), n);
    let CValue::Obj(top) = parse(&a.bytes).unwrap() else { panic!() };
    let Some(CValue::Arr(commands)) = top.get("commands") else { panic!() };
    let ids: Vec<String> = commands
        .iter()
        .map(|c| match c {
            CValue::Obj(o) => match (o.get("id"), o.get("major")) {
                (Some(CValue::Str(id)), Some(CValue::Num(m))) => format!("{id}@{m}"),
                _ => panic!(),
            },
            _ => panic!(),
        })
        .collect();
    assert!(ids.iter().any(|i| i == SHOW_MANIFEST));
    assert!(ids.iter().any(|i| i == fid_stats_cmd::COMPUTE_LIMITS));
    assert_eq!(top.get("quantity_catalogue_digest"), Some(&CValue::Str(catalogue.digest().to_string())));
}

#[test]
fn a_command_declared_twice_across_crates_is_refused() {
    let mut sources = SOURCES.to_vec();
    sources.push(Source { krate: "fid-align-copy", defs: fid_align::command_defs });
    let got = errors(build(&sources, &workspace_catalogue().unwrap()).unwrap_err());
    assert!(!got.is_empty());
    assert!(got.iter().all(|(c, r, _)| *r == RuleCode::DuplicateCommand && c.starts_with("align.")), "{got:?}");
}

fn broken() -> Result<Vec<CommandDef>, DefError> {
    Err(DefError::WebMissing)
}

#[test]
fn a_failing_crate_is_named() {
    let sources = [SOURCES[0], Source { krate: "fid-broken", defs: broken }];
    let err = declarations(&sources).unwrap_err();
    assert_eq!(err, BuildError::Declaration { krate: "fid-broken", code: DefError::WebMissing.code() });
    assert_eq!(err.code(), "declaration_build_failed");
    let CValue::Obj(o) = err.to_value() else { panic!() };
    assert_eq!(o.get("crate"), Some(&CValue::Str("fid-broken".into())));
}

/// The commands of the exported workspace manifest, keyed `id@major`, as parsed back from its
/// exact bytes.
fn workspace_commands() -> Vec<(String, std::collections::BTreeMap<String, CValue>)> {
    let export = build_workspace(&workspace_catalogue().unwrap()).unwrap();
    let CValue::Obj(top) = parse(&export.bytes).unwrap() else { panic!() };
    let Some(CValue::Arr(commands)) = top.get("commands") else { panic!() };
    commands
        .iter()
        .map(|c| {
            let CValue::Obj(o) = c else { panic!() };
            let (Some(CValue::Str(id)), Some(CValue::Num(m))) = (o.get("id"), o.get("major")) else { panic!() };
            (format!("{id}@{m}"), o.clone())
        })
        .collect()
}

fn strs(v: Option<&CValue>) -> Vec<String> {
    let Some(CValue::Arr(a)) = v else { panic!("{v:?}") };
    a.iter()
        .map(|x| match x {
            CValue::Str(s) => s.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// Whether a manifest command is projected to MCP: `mcp` among its surfaces and a projection
/// other than `never`. Read from the manifest only.
fn on_mcp(o: &std::collections::BTreeMap<String, CValue>) -> bool {
    strs(o.get("exposure")).iter().any(|s| s == "mcp")
        && !matches!(o.get("mcp_projection"), Some(CValue::Str(p)) if p == "never")
}

/// The Activity Log writes job lifecycle changes as `command` entries with the reserved ID
/// `fid_journal::stream::LIFECYCLE_COMMAND` (`job.lifecycle`, CORE.JRN.STREAM.ALOG). No
/// registry command may take that ID, or a log reader could not tell the two apart.
#[test]
fn no_command_takes_the_lifecycle_record_id() {
    let reserved = fid_journal::stream::LIFECYCLE_COMMAND;
    assert_eq!(reserved, "job.lifecycle");
    let commands = workspace_commands();
    assert!(!commands.is_empty());
    for (key, o) in &commands {
        assert_ne!(
            o.get("id"),
            Some(&CValue::Str(reserved.to_string())),
            "{key} collides with the lifecycle record ID"
        );
    }
}

/// GEO.TYPES.REG AC-6 (hand-labelled from spec/geo/types/reg/NODE.md, Design): the workspace
/// manifest carries `geo.describe_element@1`, class R0, projected to MCP as `exposed`, so the
/// tool `geo_describe_element` is generated from it.
#[test]
fn geo_describe_element_is_exposed_in_the_workspace_manifest() {
    let commands = workspace_commands();
    let (_, c) = commands.iter().find(|(id, _)| id == "geo.describe_element@1").expect("collected");
    assert_eq!(c.get("mcp_projection"), Some(&CValue::Str("exposed".into())));
    assert_eq!(c.get("side_effect"), Some(&CValue::Str("R0".into())));
    assert!(on_mcp(c));
    assert_eq!(fid_registry::tool_name("geo.describe_element", 1), "geo_describe_element");
}

/// GEO.TYPES.REG errors map onto the bus error catalogue (v2) only: every (code, reason) pair
/// `fid_geo_cmd::GeoCmdError::bus_error` returns is a published pair, and `id_collision` is
/// the shared `conflict/id_collision` (hand-labelled from crates/fid-bus/src/error.rs).
#[test]
fn geo_cmd_errors_map_onto_the_bus_catalogue() {
    use fid_geo_cmd::GeoCmdError as E;
    let id = fid_uuid::Uuid::from_u128(7);
    let all = [
        E::NotFound(id),
        E::NotGeometry(id),
        E::BadParams("x"),
        E::UnknownCommand("x".into()),
        E::IdCollision(id),
        E::BadSourceId("x"),
        E::DuplicateInput(id),
        E::DigestMismatch(id),
        E::BadOutput("x"),
        E::Geometry(fid_geo_types::GeoTypeError::Empty),
        E::KindMismatch { expected: fid_geo_types::ElementKind::Mesh, found: fid_geo_types::ElementKind::PointSet },
        E::InputLimit("x"),
        E::Edge(fid_dep::EdgeError::UnknownElement(id)),
        E::Edge(fid_dep::EdgeError::Cycle(vec![id])),
        E::Prop(fid_dep::PropError::NotInPass(id)),
        E::Id(fid_project::IdError::BadId),
        E::Internal("x"),
    ];
    for e in &all {
        let (code, reason) = e.bus_error();
        let bus = fid_bus::error::BusError::from_wire(code, reason, "d");
        assert!(bus.is_some(), "{e}: {code}/{reason} is not in the bus catalogue");
    }
    let bus = fid_bus::error::BusError::from_wire("conflict", "id_collision", "d").unwrap();
    assert_eq!(E::IdCollision(id).bus_error(), (bus.code().as_str(), bus.reason()));
}

/// CORE.STO.SET's four commands and CORE.STO.PRIV's two privacy commands are collected into the
/// workspace manifest (hand-labelled from spec/core/sto/set/NODE.md and spec/core/sto/priv/NODE.md).
#[test]
fn the_settings_commands_are_in_the_workspace_manifest() {
    let commands = workspace_commands();
    let mut settings: Vec<(String, String)> = commands
        .iter()
        .filter(|(id, _)| id.starts_with("settings."))
        .map(|(id, o)| match o.get("side_effect") {
            Some(CValue::Str(c)) => (id.clone(), c.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    settings.sort();
    let expected = [
        ("settings.add_folder@1", "W2"),
        ("settings.list_folders@1", "R0"),
        ("settings.list_values@1", "R0"),
        ("settings.remove_folder@1", "W2"),
        ("settings.reset_value@1", "W2"),
        ("settings.set_admin_value@1", "A0"),
        ("settings.set_telemetry_consent@1", "W3"),
        ("settings.set_value@1", "W2"),
        ("settings.show_privacy@1", "R0"),
    ];
    let expected: Vec<(String, String)> = expected.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(settings, expected);
}

/// REQ-CORE.STO.SET-006 / AC-5 and REQ-CORE.STO.PRIV-004 / AC-3, read from the exported manifest
/// itself: both `settings.set_admin_value@1` (A0) and `settings.set_telemetry_consent@1` (W3)
/// have no MCP exposure (surfaces cli and gui only, projection `never`, `human_only`), the
/// settings tools an MCP client can see are the three ordinary ones, the three for folders (D-131) and
/// `settings.show_privacy@1`,
/// and of the A0 commands of the workspace only the one that changes no setting of the computer is.
#[test]
fn set_admin_value_has_no_mcp_exposure_in_the_exported_manifest() {
    let commands = workspace_commands();
    let (_, admin) = commands.iter().find(|(id, _)| id == "settings.set_admin_value@1").expect("collected");
    assert_eq!(strs(admin.get("exposure")), ["cli", "gui"]);
    assert_eq!(admin.get("mcp_projection"), Some(&CValue::Str("never".into())));
    assert_eq!(admin.get("human_only"), Some(&CValue::Bool(true)));
    assert_eq!(admin.get("side_effect"), Some(&CValue::Str("A0".into())));
    assert!(!on_mcp(admin));
    let (_, consent) = commands.iter().find(|(id, _)| id == "settings.set_telemetry_consent@1").expect("collected");
    assert_eq!(strs(consent.get("exposure")), ["cli", "gui"]);
    assert_eq!(consent.get("mcp_projection"), Some(&CValue::Str("never".into())));
    assert_eq!(consent.get("human_only"), Some(&CValue::Bool(true)));
    assert_eq!(consent.get("side_effect"), Some(&CValue::Str("W3".into())));
    assert!(!on_mcp(consent));
    let settings_on_mcp: Vec<&str> =
        commands.iter().filter(|(id, o)| id.starts_with("settings.") && on_mcp(o)).map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        settings_on_mcp,
        [
            "settings.add_folder@1",
            "settings.list_folders@1",
            "settings.list_values@1",
            "settings.remove_folder@1",
            "settings.reset_value@1",
            "settings.set_value@1",
            "settings.show_privacy@1"
        ]
    );
    let a0_on_mcp: Vec<&str> = commands
        .iter()
        .filter(|(_, o)| on_mcp(o) && matches!(o.get("side_effect"), Some(CValue::Str(c)) if c == "A0"))
        .map(|(id, _)| id.as_str())
        .collect();
    // The class alone closes nothing (D-072). A new one needs a look here.
    assert_eq!(a0_on_mcp, ["decide.set_default_rule@1"]);
}

// ------------------------------------------------------------------ settings manifest

/// The workspace settings manifest collects `fid-bus`'s `bus.fs_roots`, and the exported
/// `settings-manifest.json` declares it admin and machine scope only (CORE.BUS.POL.FS REQ-006:
/// roots are an A0 admin setting). Expected values from the CORE.BUS.POL.FS Design.
#[test]
fn fs_roots_is_admin_and_machine_only_in_the_settings_manifest() {
    let names: Vec<_> = SETTINGS_SOURCES.iter().map(|s| s.krate).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(names, sorted);

    let catalogue = workspace_catalogue().unwrap();
    let registry = workspace_settings(&catalogue).unwrap();
    let bytes = registry.manifest().unwrap();
    let CValue::Obj(doc) = parse(&bytes).unwrap() else { panic!("object") };
    assert_eq!(doc["format"], CValue::Str("fid-settings-manifest/1".into()));
    let CValue::Arr(items) = &doc["settings"] else { panic!("settings") };
    let entry = items
        .iter()
        .find_map(|i| match i {
            CValue::Obj(o) if o.get("key") == Some(&CValue::Str("bus.fs_roots".into())) => Some(o),
            _ => None,
        })
        .expect("bus.fs_roots in the settings manifest");
    assert_eq!(entry["admin"], CValue::Bool(true));
    assert_eq!(entry["scopes"], CValue::Arr(vec![CValue::Str("machine".into())]));
    assert_eq!(entry["owner"], CValue::Str("bus".into()));
    assert_eq!(entry["default"], CValue::Arr(vec![]));
    // The exported manifest reads back to the same registry.
    let again = fid_store::settings::SettingsRegistry::from_manifest(&bytes, &catalogue).unwrap();
    assert_eq!(again, registry);
}

/// `fid-catalog` contributes `stats.catalog_path`: user scope only, not admin, default `""`
/// (the per-user data directory). Expected values from the RPT.CATALOG.STORE.SCHEMA Design.
#[test]
fn catalog_path_is_a_user_setting_in_the_settings_manifest() {
    let catalogue = workspace_catalogue().unwrap();
    let bytes = workspace_settings(&catalogue).unwrap().manifest().unwrap();
    let CValue::Obj(doc) = parse(&bytes).unwrap() else { panic!("object") };
    let CValue::Arr(items) = &doc["settings"] else { panic!("settings") };
    let entry = items
        .iter()
        .find_map(|i| match i {
            CValue::Obj(o) if o.get("key") == Some(&CValue::Str("stats.catalog_path".into())) => Some(o),
            _ => None,
        })
        .expect("stats.catalog_path in the settings manifest");
    assert_eq!(entry["admin"], CValue::Bool(false));
    assert_eq!(entry["scopes"], CValue::Arr(vec![CValue::Str("user".into())]));
    assert_eq!(entry["owner"], CValue::Str("stats".into()));
    assert_eq!(entry["default"], CValue::Str(String::new()));
}

/// A key declared by two crates is refused as a whole.
#[test]
fn a_setting_declared_twice_is_refused() {
    let twice = [SETTINGS_SOURCES[0], SettingsSource { krate: "fid-other", settings: SETTINGS_SOURCES[0].settings }];
    let e = settings(&twice, &geo()).unwrap_err();
    assert_eq!(e.code(), "settings_invalid");
    assert_eq!(e, BuildError::Settings { key: Some("bus.folder_limit".into()), settings_code: "duplicate_key" });
}

/// AUTO.REC.ADOPT's two adoption commands are collected into the workspace manifest as W2 and
/// exposed on MCP (hand-labelled from spec/auto/rec/adopt/NODE.md, REQ-001 and D-072).
#[test]
fn the_adoption_commands_are_open_in_the_manifest() {
    let commands = workspace_commands();
    for id in ["program.adopt_steps@1", "script.adopt_version@1"] {
        let (_, c) = commands.iter().find(|(i, _)| i == id).unwrap_or_else(|| panic!("{id} collected"));
        assert_eq!(c.get("side_effect"), Some(&CValue::Str("W2".into())), "{id}");
        assert_ne!(c.get("human_only"), Some(&CValue::Bool(true)), "{id}");
        assert_eq!(c.get("mcp_projection"), Some(&CValue::Str("exposed".into())), "{id}");
        let mut exposure = strs(c.get("exposure"));
        exposure.sort();
        assert_eq!(exposure, ["cli", "gui", "mcp"], "{id}");
    }
}

/// AUTO.REC.LIFE's ten lifecycle commands are collected into the workspace manifest:
/// register, unregister and open_draft W2; release and deprecate W3; all of them exposed (hand-labelled from
/// spec/auto/rec/life/NODE.md, REQ-003).
#[test]
fn the_lifecycle_commands_are_in_the_manifest_with_their_classes() {
    let commands = workspace_commands();
    for kind in ["program", "script"] {
        for (verb, class, human_only, projection) in [
            ("register", "W2", false, "exposed"),
            ("unregister", "W2", false, "exposed"),
            ("release", "W3", false, "exposed"),
            ("deprecate", "W3", false, "exposed"),
            ("open_draft", "W2", false, "exposed"),
        ] {
            let id = format!("{kind}.{verb}@1");
            let (_, c) = commands.iter().find(|(i, _)| *i == id).unwrap_or_else(|| panic!("{id} collected"));
            assert_eq!(c.get("side_effect"), Some(&CValue::Str(class.into())), "{id}");
            let human = c.get("human_only").cloned().unwrap_or(CValue::Bool(false));
            assert_eq!(human, CValue::Bool(human_only), "{id}");
            assert_eq!(c.get("mcp_projection"), Some(&CValue::Str(projection.into())), "{id}");
        }
    }
}

/// CORE.BUS.POL.PROJ's request commands are collected into the workspace manifest
/// (hand-labelled from spec/core/bus/pol/proj/NODE.md, Design): list and withdraw exposed on
/// MCP, reject human-only and never on MCP, the internal filing command on no surface.
#[test]
fn the_request_commands_are_in_the_manifest() {
    let commands = workspace_commands();
    let get =
        |id: &str| commands.iter().find(|(i, _)| i == id).map(|(_, c)| c.clone()).unwrap_or_else(|| panic!("{id}"));
    for (id, class, projection, human_only, mcp) in [
        ("request.list_requests@1", "R0", "exposed", false, true),
        ("request.withdraw_request@1", "W1", "exposed", false, true),
        ("request.reject_request@1", "W1", "exposed", false, true),
        ("request.file_request@1", "W1", "exposed", false, true),
        ("request.approve_request@1", "W3", "exposed", false, true),
    ] {
        let c = get(id);
        assert_eq!(c.get("side_effect"), Some(&CValue::Str(class.into())), "{id}");
        assert_eq!(c.get("mcp_projection"), Some(&CValue::Str(projection.into())), "{id}");
        assert_eq!(c.get("human_only"), Some(&CValue::Bool(human_only)), "{id}");
        assert_eq!(on_mcp(&c), mcp, "{id}");
    }
}

/// D-035: over MCP, the workspace manifest names no command an agent cannot see, and a
/// person's manifest still holds them all.
#[test]
fn the_workspace_agent_view_hides_every_command_mcp_never_projects() {
    let m = manifest_in_force(workspace_catalogue().unwrap()).unwrap();
    let decls = declarations(&SOURCES).unwrap();
    let defs: Vec<CommandDef> = decls.iter().map(|d| CommandDef::from_value(d.0.clone()).unwrap()).collect();
    let hidden: Vec<&CommandDef> = defs.iter().filter(|d| !sees(Audience::Agent, d)).collect();
    assert!(!hidden.is_empty());
    assert!(hidden.iter().any(|d| d.human_only));
    let mut log = Vec::new();
    let out = invoke_mcp(&m, &mut log, MCP_SHOW, b"{\"full\":true}").unwrap();
    let CValue::Obj(o) = parse(&out).unwrap() else { panic!() };
    let Some(CValue::Str(text)) = o.get("bytes") else { panic!() };
    // Scan the decoded strings (values and keys), not the escaped JSON text, so an ID right
    // after an escape such as `\n` is still found.
    let view = parse(text.as_bytes()).unwrap();
    // Names an agent may see: every visible ID (a hidden major of a visible name is checked as
    // `<id>@<major>` only).
    let visible: BTreeSet<&str> = defs.iter().filter(|d| sees(Audience::Agent, d)).map(|d| d.id.as_str()).collect();
    for d in &hidden {
        let full = format!("{}@{}", d.id, d.major);
        assert!(!names_in(&view, &full), "{full} named in the agent view");
        if !visible.contains(d.id.as_str()) {
            assert!(!names_in(&view, &d.id), "{full}: {} named in the agent view", d.id);
        }
    }
    assert_eq!(m.agent_view().unwrap().definitions.len(), defs.len() - hidden.len());
    assert_eq!(m.export().definitions.len(), defs.len());
}

/// Whether any decoded string of `v` (object keys included) holds `word` as a bare word.
fn names_in(v: &CValue, word: &str) -> bool {
    match v {
        CValue::Str(s) => names(s, word),
        CValue::Arr(items) => items.iter().any(|x| names_in(x, word)),
        CValue::Obj(o) => o.iter().any(|(k, x)| names(k, word) || names_in(x, word)),
        _ => false,
    }
}

fn ident(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
}

/// Whether `text` holds `word` as a bare word, anywhere (JSON fields and prose alike): the
/// character before is not in `[a-z0-9_.]`, and the one after is not either, except a `.`
/// that ends a sentence (not followed by `[a-z0-9_]`), so "see cmm.move_to." still counts.
fn names(text: &str, word: &str) -> bool {
    let t = text.as_bytes();
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let start = from + i;
        let end = start + word.len();
        let before_ok = start == 0 || !(ident(t[start - 1]) || t[start - 1] == b'.');
        let after_ok = match t.get(end) {
            None => true,
            Some(&b'.') => !t.get(end + 1).is_some_and(|&c| ident(c)),
            Some(&c) => !ident(c),
        };
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

#[test]
fn names_matches_bare_words_only() {
    assert!(names("{\"id\":\"cmm.move_to\"}", "cmm.move_to"));
    assert!(names("replaced by cmm.move_to@1.", "cmm.move_to@1"));
    assert!(names("Use cmm.move_to.", "cmm.move_to"));
    assert!(names("cmm.move_to", "cmm.move_to"));
    assert!(!names("cmm.move_tool", "cmm.move_to"));
    assert!(!names("xcmm.move_to", "cmm.move_to"));
    assert!(!names("a.cmm.move_to", "cmm.move_to"));
    assert!(!names("cmm.move_to.x", "cmm.move_to"));
    assert!(!names("cmm.move_to@12", "cmm.move_to@1"));
    assert!(!names("cmm.move_to_slow", "cmm.move_to"));
    // Control characters are boundaries once the JSON escapes are decoded.
    assert!(names("home.\ncmm.move_to", "cmm.move_to"));
    assert!(names("home.\tcmm.move_to@1", "cmm.move_to@1"));
    // In the escaped JSON text the `n` of `\n` would hide the ID; decoded, it is found.
    let doc = parse(br#"{"a":[{"description":"home.\ncmm.move_to"}],"b":"tab\tcmm.move_to@1"}"#).unwrap();
    assert!(!names(r#"home.\ncmm.move_to"#, "cmm.move_to"));
    assert!(names_in(&doc, "cmm.move_to"));
    assert!(names_in(&doc, "cmm.move_to@1"));
    assert!(names_in(&parse(br#"{"cmm.move_to":1}"#).unwrap(), "cmm.move_to"));
    assert!(!names_in(&parse(br#"{"x":"cmm.move_tool"}"#).unwrap(), "cmm.move_to"));
}

#[test]
fn lod_settings_are_display_only_and_have_machine_and_user_defaults() {
    let registry = workspace_settings(&workspace_catalogue().unwrap()).unwrap();
    for (key, default) in [
        ("point_budget", "5000000"),
        ("gpu_mem_fraction", "0.7"),
        ("upload_per_frame", "67108864"),
        ("point_path", r#""auto""#),
        ("point_splat", r#""pixel""#),
    ] {
        let setting = registry.get(&format!("viz.render.{key}")).unwrap();
        assert_eq!(setting.owner(), "viz");
        assert!(!setting.admin());
        assert_eq!(setting.default_value(), &parse(default.as_bytes()).unwrap());
        assert!(setting.allows(fid_store::settings::Scope::User));
        assert!(setting.allows(fid_store::settings::Scope::Machine));
        assert!(!setting.allows(fid_store::settings::Scope::Project));
    }
}
