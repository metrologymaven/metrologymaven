//! A sentence for each code that a command refuses with when it has nothing more exact to say. A code
//! alone does not tell a person what to do.

/// Codes, by what they end with after the last dot, and their sentences.
const WORDS: &[(&str, &str)] = &[
    ("allocation_failed", "there is not enough memory for this"),
    ("bad_band_set", "--bands needs numbers that rise from one to the next"),
    ("bad_direction", "the surface has no direction at this place, for example at the tip of a cone"),
    ("bad_source", "the command cannot use this kind of element, or the project does not have it"),
    ("cancelled", "it was stopped before it was done"),
    ("empty_cloud", "the point cloud has no points"),
    ("empty_mesh", "the mesh has no triangles"),
    ("extremes_not_found", "there is no such result of compare extreme-search"),
    ("field_incomplete", "the comparison does not have a value or a reason for every point"),
    ("field_not_found", "there is no such comparison or thickness"),
    ("id_collision", "the project already has another element under the ID that this would get"),
    ("inconsistent", "the search structure of the element does not belong to its points"),
    ("integrity_failed", "stored data of the project is damaged"),
    ("invalid_limits", "the limits of a comparison are a lower and an upper length, of which one can be missing"),
    ("invalid_parameter", "a parameter is outside the range that the command takes, or two do not go together"),
    ("mismatch", "the elements are in different coordinate frames; align them first"),
    ("missing_sensor_origin", "the cloud does not say where the scanner was; give --origin x,y,z"),
    ("no_limits", "the comparison has no limits"),
    ("no_normals", "the points have no normals; run cloud estimate-normals first"),
    ("no_source", "give at least one element to cut"),
    ("non_finite", "a value is not a finite number"),
    ("non_finite_point", "a point has a coordinate that is not a finite number"),
    ("not_found", "the project has no such element of the kind that is needed"),
    ("not_registered", "the scans were not registered together; run cloud register-global first"),
    ("not_replaceable", "this result cannot be computed again in its place"),
    ("numeric", "the computation did not reach a finite result with this data"),
    ("point_out_of_range", "a point has a coordinate that is too large"),
    ("query", "the search for neighbouring points failed"),
    ("query_out_of_range", "a point lies too far away"),
    ("recompute_shape", "computed again, the command makes other elements than before"),
    ("replay_mismatch", "computed again, the command gives another result than the journal has"),
    ("section_not_found", "there is no such section"),
    ("slice_not_found", "there is no such slice"),
    ("stale", "the selection was made on another state of the element; make it again"),
    ("stale_extremes", "the comparison has changed since the extremes were searched; search them again"),
    ("stale_selection", "the selection was made on another state of the element; make it again"),
    ("too_few_points", "there are too few points for this"),
    ("too_many_points", "there are more points than the command can take"),
    ("too_many_triangles", "there are more triangles than the command can take"),
    ("unsupported_actual", "the measured side has to be a point cloud or a mesh"),
];

pub(crate) fn words(code: &str) -> &'static str {
    let end = code.rsplit('.').next().unwrap_or(code);
    WORDS.binary_search_by(|(k, _)| (*k).cmp(end)).ok().and_then(|i| WORDS.get(i)).map_or("", |w| w.1)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn every_code_that_is_given_alone_has_a_sentence() {
        assert!(WORDS.is_sorted_by(|a, b| a.0 < b.0));
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let mut seen = 0;
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.is_dir() {
                continue;
            }
            for part in std::fs::read_to_string(path).unwrap().split("Error::new(\"").skip(1) {
                let code = part.split('"').next().unwrap();
                assert_ne!(words(code), "", "{code}");
                seen += 1;
            }
        }
        assert!(seen > 30, "{seen}");
        use fid_scan_cloud::process::Error as Cloud;
        use fid_scan_cmp::band::Error as Band;
        for code in [
            Cloud::InvalidParameter,
            Cloud::TooFewPoints,
            Cloud::EmptyCloud,
            Cloud::NoNormals,
            Cloud::MissingSensorOrigin,
            Cloud::Query,
            Cloud::Numeric,
            Cloud::Cancelled,
        ]
        .map(Cloud::code)
        .into_iter()
        .chain([Band::BadBandSet, Band::InvalidField, Band::Cancelled, Band::Stale].map(Band::code))
        .chain(["geo.selection.stale", "scan.cmp.stale_selection", "scan.mesh.stale_selection"])
        {
            assert_ne!(words(code), "", "{code}");
        }
    }
}
