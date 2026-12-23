//! Shorthands of the documented scan commands. These expand into the
//! ordinary typed flags, so duplicate, limit, policy and schema checks
//! remain in force. No other commands acquire implicit units or flags.
use crate::tree::CliParam;

pub(crate) fn positional(cmd: &str) -> bool {
    matches!(cmd, "geo.verify_chunks@1" | "geo.build_lod@1" | "geo.convert_chunks@1")
}
pub(crate) fn alias<'a>(
    cmd: &str,
    flag: &'a str,
    inline: Option<&'a str>,
    next: Option<&String>,
) -> (&'a str, Option<&'a str>) {
    match (cmd, flag) {
        ("mesh.fill_hole@1", "--loop") => ("--loop-id", inline),
        ("mesh.fill_hole@1", "--edge") => ("--boundary-edge", inline),
        ("cloud.orient_normals@1", "--sensor-origin") => ("--origin", inline),
        ("cloud.orient_normals@1", "--propagate") if inline.is_none() => ("--mode", Some("propagate")),
        ("mesh.polygonize_cloud@1", "--no-sharp-edges") if inline.is_none() => ("--sharp-edges", Some("false")),
        ("mesh.polygonize_cloud@1", "--smoothing" | "--sharp-edges")
        | ("cloud.register_global@1", "--accept-not-converged")
        | ("cloud.orient_normals@1", "--outward")
        | ("capture.render_animation@1", "--turntable" | "--legend")
            if inline.is_none() && next.is_none_or(|s| s.starts_with("--")) =>
        {
            (flag, Some("true"))
        }
        _ => (flag, inline),
    }
}

/// Refuses a value that somebody could read in another unit than the program does. `None`: nothing to refuse.
pub(crate) fn refusal(cmd: &str, param: &CliParam, value: &str) -> Option<String> {
    if (cmd, param.name.as_str()) != ("capture.render_animation@1", "axis") {
        return None;
    }
    let point = value.split(':').next().unwrap_or_default();
    // Zero is zero in every unit.
    let bare = point.split(',').map(str::trim).find(|v| v.parse::<f64>().is_ok_and(|x| x != 0.))?;
    Some(format!("parameter `axis`: the length {bare} has no unit. For example 10mm,0mm,5mm:0,0,1, where the direction after the colon has none"))
}

/// Bare SI values are allowed only for these explicitly defined scan
/// parameters. Decimal syntax is still checked by the standard parser.
pub(crate) fn quantity(cmd: &str, param: &CliParam, value: &str) -> String {
    let unit = match (cmd, param.name.as_str()) {
        ("cloud.register_global@1", "overlap_distance" | "max_corr_distance")
        | ("cloud.subsample_grid@1", "spacing")
        | ("cloud.remove_outliers@1" | "cloud.estimate_normals@1", "radius")
        | ("cloud.subsample_curvature@1", "min_spacing" | "max_spacing")
        | ("cloud.orient_normals@1", "origin")
        | ("mesh.polygonize_cloud@1", "resolution" | "max_gap" | "max_deviation")
        | ("mesh.smooth@1", "max_displacement")
        | ("mesh.remove_spikes@1", "threshold")
        | ("mesh.fill_holes@1" | "mesh.fill_hole@1", "max_perimeter" | "max_edge_length")
        | ("compare.surface_bin@1", "bands")
        | ("compare.surface_actual@1" | "compare.surface_cad@1" | "compare.surface_preview@1", "max_distance") => "m",
        ("compare.surface_actual@1" | "compare.surface_cad@1" | "compare.surface_preview@1", "max_angle") => "rad",
        _ => return value.into(),
    };
    if value.parse::<f64>().is_ok_and(f64::is_finite) {
        format!("{value} {unit}")
    } else {
        value.into()
    }
}
