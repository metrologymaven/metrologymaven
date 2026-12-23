//! Plain binary64 vector helpers in a fixed operation order (no FMA).
pub(crate) type V3 = [f64; 3];

pub(crate) fn sub(a: &V3, b: &V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn dot(a: &V3, b: &V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
pub(crate) fn cross(a: &V3, b: &V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
/// `a + k b`.
pub(crate) fn along(a: &V3, k: f64, b: &V3) -> V3 {
    [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2]]
}
/// `v / |v|`; `None` for a zero or non-finite vector.
pub(crate) fn unit(v: &V3) -> Option<V3> {
    let len = fid_num::red::norm2(v).ok()?;
    (len > 0.0).then(|| [v[0] / len, v[1] / len, v[2] / len])
}
/// The part of `v` perpendicular to the unit vector `n`.
pub(crate) fn reject(v: &V3, n: &V3) -> V3 {
    along(v, -dot(v, n), n)
}
