//! Which numbers of the reports are lengths and angles. The result schemas say so with `x-quantity` and
//! `x-unit`; people then read them in millimetres and degrees, and programs know what they get. A number
//! that is not listed is a count, a ratio, an index or a part of a direction.
use super::*;
use fid_geo_cmd::scan_def::schema;

/// Commands, by the start of their ID, and the places of lengths in their reports. `[]` is every item of
/// a list.
const LENGTHS: &[(&str, &str)] = &[
    (
        "compare.",
        "changed_inputs[].max_displacement changed_inputs[].steps[].max_displacement \
         changed_inputs[].steps[].removed_distance",
    ),
    ("compare.surface_actual", "max mean min not_judged.largest_distance"),
    ("compare.surface_cad", "max mean min not_judged.largest_distance"),
    ("compare.surface_bin", "summary[].lower summary[].upper"),
    ("compare.extreme_search", "negative[].position[] negative[].value positive[].position[] positive[].value"),
    ("compare.point_add_label", "anchor[] value"),
    ("compare.point_add_labels_extremes", "placed[].anchor[] placed[].value"),
    ("compare.thickness_wall", "max mean min min_with_edges"),
    ("compare.thickness_material", "max mean min min_with_edges"),
    ("compare.thickness_stats", "limits[] regions[].max regions[].mean regions[].min regions[].min_with_edges"),
    (
        "compare.edge_trim",
        "spacing method.search normal.max normal.mean normal.min normal.rms trim.max trim.mean trim.min trim.rms \
         stations[].actual[] stations[].normal stations[].point[] stations[].s_arc stations[].trim",
    ),
    ("compare.section_create", "planes[].point[]"),
    ("compare.section_compare", "planes[].max planes[].mean planes[].min planes[].rms"),
    ("compare.section_slice_cloud", "slices[].point[]"),
    (
        "compare.section_fit_slice",
        "frame.origin[] feature.a feature.b feature.c[] feature.length feature.p[] feature.r feature.width \
         stats.max stats.mean stats.min stats.rms stats.std_dev",
    ),
    (
        "compare.point_evaluate",
        "points[].comparison.lower points[].comparison.upper points[].displacement points[].value \
         points[].statement.could_miss points[].statement.search_radius points[].statement.this_face.smallest points[].statement.this_face.middle \
         points[].statement.this_face.largest points[].statement.this_face.worst[].deviation \
         points[].statement.unclear.farthest points[].statement.unclear.points[].distance \
         points[].statement.not_judged.farthest points[].statement.not_judged.left_out_worst",
    ),
    ("cloud.register_pair", "max_corr_distance overlap_distance pose_uncertainty"),
    ("mesh.polygonize_", "largest_deviation largest_point_distance max_gap resolution"),
    ("mesh.polygonize_scans", "grid_origin[] overlap_distance"),
    ("mesh.smooth", "max_displacement rms_displacement"),
    ("mesh.remove_", "max_displacement rms_displacement"),
    ("mesh.thin", "input_vertices_to_output max_surface_distance max_vertex_distance output_vertices_to_input"),
    ("mesh.cut_selection", "loops[].perimeter"),
    ("mesh.check_defects", DEFECTS),
];
/// Where a defect is, below its kind.
const DEFECTS: &str = "degenerates.locations[].point[] duplicates.locations[].point[] \
     nonmanifold_edges.locations[].point[] nonmanifold_vertices.locations[].point[] \
     self_intersections.locations[].point[] winding_inconsistencies.locations[].point[]";

/// The result schema of a command: its outputs and its report, or the report alone for one that makes no
/// element. The commands of comparison points (`fid-scan-cpt`) are described here too.
pub(crate) fn result_schema(id: &str, reads: bool) -> CValue {
    let mut report = BTreeMap::from([("type".to_owned(), text("object"))]);
    for (_, places) in LENGTHS.iter().filter(|(start, _)| id.starts_with(start)) {
        places.split_whitespace().for_each(|place| declare(&mut report, place));
    }
    if id == "mesh.repair" {
        for side in ["before", "after"] {
            DEFECTS.split_whitespace().for_each(|place| declare(&mut report, &format!("{side}.{place}")));
        }
    }
    let report = CValue::Obj(report);
    if reads || id == "compare.point_evaluate" {
        return report;
    }
    if id == "compare.point_create" || id.ends_with("_create_points") {
        return schema(&[("outputs", "ids"), ("offset?", "number")]);
    }
    let mut whole = schema(&[("outputs", "array"), ("report", "object")]);
    if let CValue::Obj(o) = &mut whole {
        if let Some(CValue::Obj(properties)) = o.get_mut("properties") {
            properties.insert("report".into(), report);
        }
    }
    whole
}

/// Says in the schema `at` that the numbers at `place` are metres.
fn declare(at: &mut BTreeMap<String, CValue>, place: &str) {
    let child = |at: &mut BTreeMap<String, CValue>, key: &str, rest: &str| {
        if let CValue::Obj(o) = at.entry(key.to_owned()).or_insert_with(|| CValue::Obj(BTreeMap::new())) {
            declare(o, rest);
        }
    };
    if place.is_empty() {
        at.extend([("x-quantity".to_owned(), text("length")), ("x-unit".to_owned(), text("m"))]);
    } else if let Some(rest) = place.strip_prefix("[]") {
        child(at, "items", rest);
    } else {
        let place = place.trim_start_matches('.');
        let end = place.find(['.', '[']).unwrap_or(place.len());
        let (key, rest) = place.split_at(end);
        if let CValue::Obj(properties) =
            at.entry("properties".to_owned()).or_insert_with(|| CValue::Obj(BTreeMap::new()))
        {
            child(properties, key, rest);
        }
    }
}
