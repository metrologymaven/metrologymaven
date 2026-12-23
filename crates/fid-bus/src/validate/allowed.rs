//! What the refusal of an `enum` says: the values the schema allows and the one nearest to what was
//! given. Both come from the schema. The given value itself is never repeated, as it can be private.
use fid_registry::query::levenshtein;

/// Most values that are listed.
const LISTED: usize = 24;
/// Longest text that is compared with the allowed values, in characters.
const COMPARED: usize = 64;

/// `allowed` and `given` in canonical JSON.
pub(super) fn message(allowed: &[Vec<u8>], given: &[u8]) -> String {
    let show = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
    let mut names: Vec<String> = allowed.iter().take(LISTED).map(|v| show(v)).collect();
    if allowed.len() > LISTED {
        names.push(format!("and {} more", allowed.len() - LISTED));
    }
    let mut out = format!("value is not one of the allowed values: {}", names.join(", "));
    if let Some(near) = nearest(allowed, given) {
        out.push_str(&format!("; did you mean {}?", show(near)));
    }
    out
}

/// The first allowed text that differs from `given` in the fewest characters, at most a third of its own.
fn nearest<'a>(allowed: &'a [Vec<u8>], given: &[u8]) -> Option<&'a [u8]> {
    let word = |v: &[u8]| -> Option<String> {
        let s = std::str::from_utf8(v).ok()?.strip_prefix('"')?.strip_suffix('"')?;
        let plain: String =
            s.chars().take(COMPARED + 1).map(|c| if c == '-' { '_' } else { c.to_ascii_lowercase() }).collect();
        (plain.chars().count() <= COMPARED).then_some(plain)
    };
    let given = word(given)?;
    let mut best: Option<(usize, &[u8])> = None;
    for v in allowed {
        let Some(w) = word(v) else { continue };
        let d = levenshtein(&given, &w);
        if d <= w.chars().count() / 3 && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, v));
        }
    }
    best.map(|(_, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed() -> Vec<Vec<u8>> {
        [r#""point_to_plane""#, r#""point_to_point""#, r#""ray""#, "3"].map(|s| s.as_bytes().to_vec()).to_vec()
    }
    #[test]
    fn it_names_the_values_and_the_nearest() {
        let list = r#"value is not one of the allowed values: "point_to_plane", "point_to_point", "ray", 3"#;
        for (given, near) in [
            (r#""Point-To-Plain""#, Some(r#""point_to_plane""#)),
            (r#""rey""#, Some(r#""ray""#)),
            (r#""secret""#, None),
            (r#""""#, None),
            ("4", None),
            ("{}", None),
        ] {
            let want = near.map_or(list.to_string(), |n| format!("{list}; did you mean {n}?"));
            assert_eq!(message(&allowed(), given.as_bytes()), want);
        }
    }
    #[test]
    fn it_never_repeats_what_was_given_and_stays_short() {
        assert!(!message(&allowed(), br#""pointtoplane""#).contains("pointtoplane"));
        let many: Vec<Vec<u8>> = (0..100).map(|i| format!("{i}").into_bytes()).collect();
        assert!(message(&many, b"1000").ends_with("23, and 76 more"));
        let long = format!("\"{}\"", "a".repeat(1 << 20));
        assert!(message(&allowed(), long.as_bytes()).len() < 200);
    }
}
