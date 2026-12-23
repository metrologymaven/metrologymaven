//! Shorthands of the documented scan commands. These expand into the
//! ordinary typed flags, so duplicate, limit, policy and schema checks
//! remain in force. No other commands acquire implicit flags, and no number
//! acquires a unit.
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
