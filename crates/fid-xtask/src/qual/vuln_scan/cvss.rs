//! The base score of a CVSS 3.0 or 3.1 vector (first.org, CVSS v3.1 specification, section 7.1).
//!
//! Version 2 and version 4 vectors give no score here: version 4 is a table of 270 groups and not a
//! formula. The caller then falls back on the label of the database, or on the worst band.

/// The score in tenths, 0 to 100. `None` when the text is no whole version 3 vector.
pub fn base_score(vector: &str) -> Option<u32> {
    let mut parts = vector.split('/');
    if !matches!(parts.next(), Some("CVSS:3.0" | "CVSS:3.1")) {
        return None;
    }
    let mut metrics: [Option<&str>; 8] = [None; 8];
    for part in parts {
        let (name, value) = part.split_once(':')?;
        let place = ["AV", "AC", "PR", "UI", "S", "C", "I", "A"].iter().position(|n| *n == name);
        match place.and_then(|i| metrics.get_mut(i)) {
            Some(slot @ None) => *slot = Some(value),
            // Twice.
            Some(Some(_)) => return None,
            // A temporal or environmental metric does not change the base score.
            None => {}
        }
    }
    let [av, ac, pr, ui, s, c, i, a] = metrics;
    let changed = match s? {
        "U" => false,
        "C" => true,
        _ => return None,
    };
    let av = weight(av?, &[("N", 0.85), ("A", 0.62), ("L", 0.55), ("P", 0.2)])?;
    let ac = weight(ac?, &[("L", 0.77), ("H", 0.44)])?;
    let pr = match changed {
        false => weight(pr?, &[("N", 0.85), ("L", 0.62), ("H", 0.27)])?,
        true => weight(pr?, &[("N", 0.85), ("L", 0.68), ("H", 0.5)])?,
    };
    let ui = weight(ui?, &[("N", 0.85), ("R", 0.62)])?;
    let loss = |m: &str| weight(m, &[("H", 0.56), ("L", 0.22), ("N", 0.0)]);
    let iss = 1.0 - (1.0 - loss(c?)?) * (1.0 - loss(i?)?) * (1.0 - loss(a?)?);
    let impact = if changed {
        // (iss - 0.02)^15, by multiplication: the same bits on every system.
        let x = iss - 0.02;
        let (x2, x4) = (x * x, (x * x) * (x * x));
        7.52 * (iss - 0.029) - 3.25 * ((x4 * x4) * x4 * x2 * x)
    } else {
        6.42 * iss
    };
    if impact <= 0.0 {
        return Some(0);
    }
    let exploitability = 8.22 * av * ac * pr * ui;
    let sum = impact + exploitability;
    Some(round_up(if changed { 1.08 * sum } else { sum }.min(10.0)))
}

fn weight(value: &str, table: &[(&str, f64)]) -> Option<f64> {
    table.iter().find(|(name, _)| *name == value).map(|(_, w)| *w)
}

/// `Roundup` of the specification's appendix A, in tenths: the next tenth, unless the number is one
/// already but for the error of the machine.
fn round_up(x: f64) -> u32 {
    let hundred_thousandths = (x * 100_000.0).round() as u32;
    hundred_thousandths.div_ceil(10_000)
}
