//! Reader-only PTX scratch adapter. Keep each scan's transform separate from
//! raw point coordinates. No working-document types or journal writes.
use super::*;
use std::str::Lines;
fn line<'a>(lines: &mut Lines<'a>) -> Result<&'a str> {
    let text = lines.next().ok_or("truncated_file")?;
    if text.len() > 4096 {
        return Err("limit_exceeded");
    }
    Ok(text.trim())
}
fn values<const N: usize>(text: &str) -> Result<[f64; N]> {
    let mut tokens = text.split_ascii_whitespace();
    let mut out = [0_f64; N];
    for v in &mut out {
        *v = tokens.next().ok_or("malformed")?.parse().map_err(|_| "malformed")?;
        if !v.is_finite() {
            return Err("malformed");
        }
    }
    if tokens.next().is_some() {
        return Err("malformed");
    }
    Ok(out)
}
fn size(text: &str) -> Result<u64> {
    text.parse().ok().filter(|n| *n > 0).ok_or("malformed")
}
pub(super) fn read(bytes: &[u8], b: &mut Budget) -> Result<NormalisedDoc> {
    b.charge_bytes(bytes.len() as u64).map_err(|e| e.code())?;
    let mut lines = std::str::from_utf8(bytes).map_err(|_| "malformed")?.lines();
    let mut result = NormalisedDoc::default();
    let (mut scans, mut missing) = (0_u64, 0_u64);
    while lines.clone().next().is_some() {
        let cols = size(line(&mut lines)?)?;
        let rows = size(line(&mut lines)?)?;
        let n = cols.checked_mul(rows).ok_or("limit_exceeded")?;
        b.charge_elements(n, Position::byte(0)).map_err(|e| e.code())?;
        b.charge_alloc(256, Position::byte(0)).map_err(|e| e.code())?;
        reserve(b, n)?;
        for _ in 0..4 {
            values::<3>(line(&mut lines)?)?;
        }
        let mut matrix = [[0.; 4]; 4];
        for row in &mut matrix {
            *row = values(line(&mut lines)?)?;
        }
        for (i, a) in matrix.iter().take(3).enumerate() {
            for (j, c) in matrix.iter().take(3).enumerate() {
                let dot = a[0] * c[0] + a[1] * c[1] + a[2] * c[2];
                if !dot.is_finite() || (dot - if i == j { 1. } else { 0. }).abs() > 1e-9 {
                    return Err("malformed");
                }
            }
        }
        field(&mut result, &format!("transform_{scans}"), &matrix)?;
        for _ in 0..n {
            let text = line(&mut lines)?;
            let xyz = match text.split_ascii_whitespace().count() {
                4 => {
                    let [x, y, z, _] = values(text)?;
                    [x, y, z]
                }
                7 => {
                    let [x, y, z, _, r, g, b] = values(text)?;
                    if [r, g, b].iter().any(|v| v.fract() != 0. || !(0.0..=255.).contains(v)) {
                        return Err("malformed");
                    }
                    [x, y, z]
                }
                _ => return Err("malformed"),
            };
            if xyz == [0.; 3] {
                missing += 1;
            } else {
                result.coordinates.push(xyz);
            }
        }
        scans += 1;
    }
    if scans == 0 {
        return Err("truncated_file");
    }
    result.counts.insert("point_sets".into(), scans);
    result.counts.insert("points".into(), result.coordinates.len() as u64);
    result.counts.insert("missing_returns".into(), missing);
    Ok(result)
}
