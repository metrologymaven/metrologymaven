//! Which texts can be the ID of a principal, the person or program that a command runs for.
//!
//! IDs are compared byte for byte, and two spellings of one identity must never pass as two principals. So
//! there is one spelling only: letters are small, and any other text is refused and not changed. The one
//! exception is the ID that Windows gives an account, its SID: Windows always writes it with a capital `S`
//! ("SID Components", Microsoft Learn), so that is its one spelling, and `s-1-…` is refused.

/// Longest ID of a principal, in bytes. A SID may be longer; its own form bounds it.
pub const MAX_PRINCIPAL_ID_BYTES: usize = 128;

/// Most sub-authorities of a SID (`SID_MAX_SUB_AUTHORITIES`).
const MAX_SUB_AUTHORITIES: usize = 15;

/// Whether `s` can be the ID of a principal: a SID as Windows writes it, or 1 to [`MAX_PRINCIPAL_ID_BYTES`]
/// printable ASCII characters without a space and without a capital letter.
///
/// ```
/// use fid_types::is_principal_id;
/// assert!(is_principal_id("uid:1000") && is_principal_id("jo@example.org"));
/// assert!(is_principal_id("S-1-5-21-1-2-3-1001"));
/// assert!(!is_principal_id("s-1-5-21-1-2-3-1001") && !is_principal_id("Jo"));
/// ```
pub fn is_principal_id(s: &str) -> bool {
    if s.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("S-1-")) {
        return is_sid(s);
    }
    (1..=MAX_PRINCIPAL_ID_BYTES).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_graphic() && !b.is_ascii_uppercase())
}

/// `S-1-`, the authority and 1 to 15 sub-authorities, in decimal without a zero in front.
fn is_sid(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("S-1-") else { return false };
    let number = |part: &str, max: u64| {
        part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
            && part.parse::<u64>().is_ok_and(|n| n <= max)
    };
    let mut parts = rest.split('-');
    // Windows writes an authority of 2^32 and more in another way; no account has one.
    let authority = parts.next().is_some_and(|p| number(p, u64::from(u32::MAX)));
    let subs: Vec<&str> = parts.take(MAX_SUB_AUTHORITIES + 1).collect();
    authority && (1..=MAX_SUB_AUTHORITIES).contains(&subs.len()) && subs.iter().all(|p| number(p, u64::from(u32::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sid_has_one_spelling() {
        let longest = format!("S-1-5{}", "-4294967295".repeat(MAX_SUB_AUTHORITIES));
        for good in ["S-1-5-21-1-2-3-1001", "S-1-5-18", "S-1-12-1-3040853134-1108450112-1-2", "S-1-0-0", &longest] {
            assert!(is_principal_id(good), "{good}");
        }
        let too_many = format!("{longest}-1");
        for bad in [
            "s-1-5-21-1-2-3-1001",
            "S-1-5-21-1-2-3-01001",
            "S-1-05-21-1",
            "S-1-5",
            "S-1-5-",
            "S-1-",
            "S-1-5-21-+1",
            "S-1-5-21-1 ",
            "S-1-5-4294967296",
            "S-1-5-21-x",
            "S-2-5-21-1",
            "S",
            &too_many,
        ] {
            assert!(!is_principal_id(bad), "{bad}");
        }
    }

    #[test]
    fn everything_else_is_printable_and_small() {
        let longest = "x".repeat(MAX_PRINCIPAL_ID_BYTES);
        for good in ["uid:0", "alice", "jo@example.org", "s", "s-2", &longest] {
            assert!(is_principal_id(good), "{good}");
        }
        for bad in ["", "a b", "Alice", "caf\u{e9}", "a\tb", &format!("{longest}x")] {
            assert!(!is_principal_id(bad), "{bad}");
        }
    }
}
