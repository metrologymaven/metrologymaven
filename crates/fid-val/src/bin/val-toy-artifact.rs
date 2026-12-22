//! Deterministic toy kernel artifact speaking the `fid-kernel-wasm` / `fid-xart` stdin/stdout
//! protocol for `fixtures/man/val-toy-v1` (`KRN.MAN.VAL.RUN` AC-1..AC-4).
//!
//! Uses only `fid-num::f` transcendentals so outputs are bit-identical across Windows, Linux
//! and macOS.

use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_val::call::{digest, hex, points_of, unhex};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::ExitCode;

const MAX_CALL_BYTES: usize = 8 * 1024 * 1024;

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

fn object(members: &[(&str, CValue)]) -> CValue {
    CValue::Obj(members.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
}

fn emit(exit: u8, answer: &CValue) -> ExitCode {
    match to_canonical_bytes(answer) {
        Ok(bytes) if std::io::stdout().write_all(&bytes).is_ok() => ExitCode::from(exit),
        _ => ExitCode::from(3),
    }
}

/// A call that is not one: exit 2.
fn malformed() -> ExitCode {
    emit(2, &object(&[("error", text("malformed_call"))]))
}

/// The kernel's number format: the bits as 16 hexadecimal digits.
fn bits(x: f64) -> CValue {
    CValue::Str(format!("{:016x}", plus_zero(x).to_bits()))
}

fn vector(v: [f64; 3]) -> CValue {
    CValue::Arr(v.map(bits).to_vec())
}

fn abs_f64(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & !(1u64 << 63))
}

fn plus_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Deterministic 3x3 symmetric Jacobi eigen-decomposition returning the unit eigenvector of
/// the smallest eigenvalue, sign-canonicalised (first component with `|c| > 1e-12` positive).
fn smallest_eigenvector_3x3(mut a: [[f64; 3]; 3]) -> Option<[f64; 3]> {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..32 {
        for &(p, q) in &[(0usize, 1usize), (0, 2), (1, 2)] {
            let apq = a[p][q];
            if abs_f64(apq) <= 1e-30 {
                continue;
            }
            let tau = (a[q][q] - a[p][p]) / (2.0 * apq);
            let root = fid_num::f::sqrt(1.0 + tau * tau).ok()?;
            let t = if tau >= 0.0 { 1.0 / (tau + root) } else { -1.0 / (-tau + root) };
            let c = 1.0 / fid_num::f::sqrt(1.0 + t * t).ok()?;
            let s = t * c;

            let app = a[p][p];
            let aqq = a[q][q];
            a[p][p] = app - t * apq;
            a[q][q] = aqq + t * apq;
            a[p][q] = 0.0;
            a[q][p] = 0.0;
            for r in 0..3 {
                if r != p && r != q {
                    let arp = a[r][p];
                    let arq = a[r][q];
                    a[r][p] = c * arp - s * arq;
                    a[p][r] = a[r][p];
                    a[r][q] = s * arp + c * arq;
                    a[q][r] = a[r][q];
                }
            }
            for row in &mut v {
                let vp = row[p];
                let vq = row[q];
                row[p] = c * vp - s * vq;
                row[q] = s * vp + c * vq;
            }
        }
    }
    let mut best = 0usize;
    if a[1][1] < a[best][best] {
        best = 1;
    }
    if a[2][2] < a[best][best] {
        best = 2;
    }
    let mut e = [v[0][best], v[1][best], v[2][best]];
    let n = fid_num::f::sqrt(e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).ok()?;
    if n == 0.0 || !n.is_finite() {
        return None;
    }
    e = [e[0] / n, e[1] / n, e[2] / n];
    // Canonical sign.
    for c in e {
        if abs_f64(c) > 1e-12 {
            if c < 0.0 {
                e = [-e[0], -e[1], -e[2]];
            }
            break;
        }
    }
    Some([plus_zero(e[0]), plus_zero(e[1]), plus_zero(e[2])])
}

fn fit_plane(pts: &[[f64; 3]]) -> Result<([f64; 3], [f64; 3], f64), &'static str> {
    if pts.len() < 3 {
        return Err("insufficient_points");
    }
    let n = pts.len() as f64;
    let mut c = [0.0; 3];
    for p in pts {
        c[0] += p[0];
        c[1] += p[1];
        c[2] += p[2];
    }
    c = [plus_zero(c[0] / n), plus_zero(c[1] / n), plus_zero(c[2] / n)];
    let mut cov = [[0.0; 3]; 3];
    for p in pts {
        let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    let normal = smallest_eigenvector_3x3(cov).ok_or("degenerate_plane")?;
    let mut ss = 0.0;
    for p in pts {
        let r = (p[0] - c[0]) * normal[0] + (p[1] - c[1]) * normal[1] + (p[2] - c[2]) * normal[2];
        ss += r * r;
    }
    let rms = fid_num::f::sqrt(ss / n).map_err(|_| "numeric_error")?;
    Ok((c, normal, plus_zero(rms)))
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        for row in (col + 1)..3 {
            if abs_f64(a[row][col]) > abs_f64(a[piv][col]) {
                piv = row;
            }
        }
        if abs_f64(a[piv][col]) <= 1e-18 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let diag = a[col][col];
        for row in (col + 1)..3 {
            let f = a[row][col] / diag;
            a[row][col] = 0.0;
            for k in (col + 1)..3 {
                a[row][k] -= f * a[col][k];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; 3];
    for i in (0..3).rev() {
        let mut s = b[i];
        for k in (i + 1)..3 {
            s -= a[i][k] * x[k];
        }
        x[i] = s / a[i][i];
        if !x[i].is_finite() {
            return None;
        }
    }
    Some(x)
}

struct CircleFit {
    centre: [f64; 3],
    normal: [f64; 3],
    radius: f64,
    rms: f64,
}

fn fit_circle(pts: &[[f64; 3]]) -> Result<CircleFit, &'static str> {
    if pts.len() < 3 {
        return Err("insufficient_points");
    }
    let (centroid, normal, _) = fit_plane(pts)?;
    // Orthonormal 2D frame (u, v) in plane orthogonal to `normal`.
    let helper = if abs_f64(normal[0]) < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u_raw = [
        normal[1] * helper[2] - normal[2] * helper[1],
        normal[2] * helper[0] - normal[0] * helper[2],
        normal[0] * helper[1] - normal[1] * helper[0],
    ];
    let un = fid_num::f::sqrt(u_raw[0] * u_raw[0] + u_raw[1] * u_raw[1] + u_raw[2] * u_raw[2])
        .map_err(|_| "degenerate_circle")?;
    if un == 0.0 {
        return Err("degenerate_circle");
    }
    let u = [u_raw[0] / un, u_raw[1] / un, u_raw[2] / un];
    let v =
        [normal[1] * u[2] - normal[2] * u[1], normal[2] * u[0] - normal[0] * u[2], normal[0] * u[1] - normal[1] * u[0]];

    // Kasa algebraic fit in 2D local coordinates: 2*cx*x + 2*cy*y + d = x^2 + y^2.
    let mut ata = [[0.0; 3]; 3];
    let mut atb = [0.0; 3];
    for p in pts {
        let dp = [p[0] - centroid[0], p[1] - centroid[1], p[2] - centroid[2]];
        let x = dp[0] * u[0] + dp[1] * u[1] + dp[2] * u[2];
        let y = dp[0] * v[0] + dp[1] * v[1] + dp[2] * v[2];
        let row = [2.0 * x, 2.0 * y, 1.0];
        let rhs = x * x + y * y;
        for i in 0..3 {
            atb[i] += row[i] * rhs;
            for j in 0..3 {
                ata[i][j] += row[i] * row[j];
            }
        }
    }
    let sol = solve_3x3(ata, atb).ok_or("degenerate_circle")?;
    let (cx, cy, d) = (sol[0], sol[1], sol[2]);
    let r_sq = cx * cx + cy * cy + d;
    if r_sq <= 0.0 || !r_sq.is_finite() {
        return Err("degenerate_circle");
    }
    let radius = fid_num::f::sqrt(r_sq).map_err(|_| "numeric_error")?;
    let centre = [
        plus_zero(centroid[0] + cx * u[0] + cy * v[0]),
        plus_zero(centroid[1] + cx * u[1] + cy * v[1]),
        plus_zero(centroid[2] + cx * u[2] + cy * v[2]),
    ];
    let mut ss = 0.0;
    for p in pts {
        let dp = [p[0] - centre[0], p[1] - centre[1], p[2] - centre[2]];
        let x = dp[0] * u[0] + dp[1] * u[1] + dp[2] * u[2];
        let y = dp[0] * v[0] + dp[1] * v[1] + dp[2] * v[2];
        let rad_i = fid_num::f::sqrt(x * x + y * y).map_err(|_| "numeric_error")?;
        let dr = rad_i - radius;
        ss += dr * dr;
    }
    let rms = fid_num::f::sqrt(ss / (pts.len() as f64)).map_err(|_| "numeric_error")?;
    Ok(CircleFit { centre, normal, radius: plus_zero(radius), rms: plus_zero(rms) })
}

fn output(kind: &str, feature: &[(&str, CValue)], rms: f64) -> CValue {
    let mut members = feature.to_vec();
    members.push(("kind", text(kind)));
    object(&[("feature", object(&members)), ("stats", object(&[("rms", bits(rms))]))])
}

/// The answer to a call, or `None` if it is malformed.
fn respond(call: &BTreeMap<String, CValue>) -> Option<ExitCode> {
    let string = |name: &str| match call.get(name) {
        Some(CValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    let (algorithm, params) = (string("algorithm")?, unhex(string("params")?)?);
    let Some([CValue::Obj(input)]) = call.get("inputs").and_then(|v| match v {
        CValue::Arr(inputs) => Some(inputs.as_slice()),
        _ => None,
    }) else {
        return None;
    };
    let (Some(CValue::Str(bytes)), Some(CValue::Str(claimed))) = (input.get("bytes"), input.get("sha256")) else {
        return None;
    };
    let (bytes, seed) = (unhex(bytes)?, call.get("seed"));
    if call.len() != 3 + usize::from(seed.is_some()) {
        return None;
    }

    let refused = |code: &str, reason: &str| Some(emit(1, &object(&[("error", text(code)), ("reason", text(reason))])));
    let failed = |reason: &str| refused("algorithm_failed", reason);
    if digest(&bytes).as_str() != claimed {
        return Some(emit(1, &object(&[("error", text("digest_mismatch"))])));
    }
    let Some(points) = points_of(&bytes) else {
        return failed("malformed_points");
    };
    let wanted: &[u8] = match algorithm {
        "toy.plane.ls@1.0.0" => br#"{"method":"orthogonal_ls"}"#,
        "toy.circle.ls@1.0.0" => br#"{"method":"algebraic_ls"}"#,
        _ => return Some(emit(1, &object(&[("error", text("unknown_algorithm"))]))),
    };
    if params != wanted {
        return refused("invalid_params", "method");
    }
    let output = if algorithm == "toy.plane.ls@1.0.0" {
        match fit_plane(&points) {
            Ok((point, normal, rms)) => output("plane", &[("p", vector(point)), ("n", vector(normal))], rms),
            Err(reason) => return failed(reason),
        }
    } else {
        match fit_circle(&points) {
            Ok(fit) => {
                let feature = [("c", vector(fit.centre)), ("n", vector(fit.normal)), ("r", bits(fit.radius))];
                output("circle3", &feature, fit.rms)
            }
            Err(reason) => return failed(reason),
        }
    };
    let output = to_canonical_bytes(&output).ok()?;
    let mut answer = vec![
        ("algorithm", text(algorithm)),
        ("input_digests", CValue::Arr(vec![text(claimed)])),
        ("output", CValue::Str(hex(&output))),
        ("kernel", text(fid_kci::UNRELEASED)),
        ("output_digest", text(digest(&output).as_str())),
        ("params_digest", text(digest(&params).as_str())),
    ];
    answer.extend(seed.map(|s| ("seed", s.clone())));
    Some(emit(0, &object(&answer)))
}

fn main() -> ExitCode {
    let mut raw = Vec::new();
    let read = std::io::stdin().take((MAX_CALL_BYTES as u64) + 1).read_to_end(&mut raw);
    if read.is_err() || raw.len() > MAX_CALL_BYTES {
        return malformed();
    }
    match parse_with_limits(&raw, MAX_CALL_BYTES, 16) {
        Ok(CValue::Obj(call)) => respond(&call).unwrap_or_else(malformed),
        _ => malformed(),
    }
}
