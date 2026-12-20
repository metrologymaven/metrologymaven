//! The point list `rdl-points/v1`, the input of a fit that a record names by its digest. Format:
//! `spec/unc/rdl/gen/lsnull/NODE.md`.

use fid_canon::{parse_with_limits, CValue};

use crate::record::decimal_ok;
use crate::RdlError;

/// Format tag of a point list.
pub const POINTS_FORMAT: &str = "rdl-points/v1";
/// Largest point list, in bytes: more than 200 000 points of three 16-digit numbers.
pub const MAX_POINTS_BYTES: usize = 16 * 1024 * 1024;
const MAX_POINTS_DEPTH: usize = 4;

/// The points of `{"format":"rdl-points/v1","points":[["x","y","z"],…],"unit":"m"}`, each decimal
/// rounded to the nearest `f64`, and `-0.0` read as `0.0`. The bytes are not compared with the
/// canonical form: the digest in the record already fixes them.
pub fn parse_points(bytes: &[u8]) -> Result<Vec<[f64; 3]>, RdlError> {
    let bad = |field: &str, reason| RdlError::SchemaInvalid { field: field.to_string(), reason };
    let value = parse_with_limits(bytes, MAX_POINTS_BYTES, MAX_POINTS_DEPTH)
        .map_err(|_| bad("", "not JSON within the limits of size and depth"))?;
    let CValue::Obj(members) = &value else { return Err(bad("", "not an object")) };
    let is = |name: &str, want: &str| matches!(members.get(name), Some(CValue::Str(s)) if s == want);
    if !is("format", POINTS_FORMAT) {
        return Err(bad("format", "not rdl-points/v1"));
    }
    if !is("unit", "m") {
        return Err(bad("unit", "not m"));
    }
    let Some(CValue::Arr(items)) = members.get("points") else { return Err(bad("points", "not a list")) };
    if members.len() != 3 {
        return Err(bad("", "has other members than format, points and unit"));
    }
    let number = |v: &CValue| match v {
        CValue::Str(s) if decimal_ok(s) => s.parse::<f64>().ok().filter(|x| x.is_finite()).map(|x| x + 0.0),
        _ => None,
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let found = match item {
                CValue::Arr(numbers) => match numbers.as_slice() {
                    [x, y, z] => number(x).zip(number(y)).zip(number(z)).map(|((x, y), z)| [x, y, z]),
                    _ => None,
                },
                _ => None,
            };
            found.ok_or_else(|| bad(&format!("points[{i}]"), "not three finite decimals"))
        })
        .collect()
}
