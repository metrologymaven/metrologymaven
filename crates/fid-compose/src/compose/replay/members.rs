//! Says in words which members of the events of an entry came out differently (`CORE.RPL.EXEC.REPORT` REQ-028). Without
//! it, a result that has one sentence more than before reads like one with another diameter.
//!
//! The sentence that all numbers are the same calms the reader down, so it is said only if nothing that differs can hold
//! a number: in doubt it is left out. And whoever writes a project writes its entries. So nothing that only the entry has
//! is repeated, neither a name nor a text; only numbers are.

use fid_canon::CValue;

/// Most members that are named; the others are counted.
const NAMED: usize = 8;

/// The first few names of a kind, and how many there are.
#[derive(Default)]
struct Names {
    first: Vec<String>,
    count: usize,
}

impl Names {
    fn add(&mut self, name: impl FnOnce() -> String) {
        self.count += 1;
        if self.first.len() < NAMED {
            self.first.push(name());
        }
    }

    fn list(&self) -> String {
        let more = self.count.saturating_sub(self.first.len());
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        format!("{}{more}", self.first.join(", "))
    }
}

#[derive(Default)]
struct Found {
    /// Members of both with another value.
    changed: Names,
    /// Members that only the replay has.
    new: Names,
    /// Members that only the entry has.
    gone: usize,
    /// Digests that differ, of something that is not in the entry.
    digests: Names,
    /// Something that differs is or may hold a number.
    doubt: bool,
    /// Numbers that both have and that are the same, bit for bit.
    same: u64,
}

/// The number that `v` is or, as a quantity has it, writes out.
fn number(v: &CValue) -> Option<f64> {
    match v {
        CValue::Num(n) => Some(*n),
        CValue::Str(s) if s.bytes().any(|b| b.is_ascii_digit()) => s.parse().ok(),
        _ => None,
    }
}

/// Whether a number may be in `v`, in whatever way it is written: `25.1 mm`, or its bits as `0x3ff0...`.
fn may_hold_a_number(v: &CValue) -> bool {
    match v {
        CValue::Num(_) | CValue::I64(_) | CValue::U64(_) | CValue::F64Bits(_) => true,
        CValue::Str(s) => {
            let s = s.to_lowercase();
            s.chars().any(char::is_numeric) || ["inf", "nan"].iter().any(|word| s.contains(word))
        }
        CValue::Arr(items) => items.iter().any(may_hold_a_number),
        CValue::Obj(o) => o.values().any(may_hold_a_number),
        CValue::Bool(_) | CValue::Null => false,
    }
}

fn is_digest(v: &CValue) -> bool {
    matches!(v, CValue::Str(s) if fid_types::Digest::parse(s).is_ok())
}

/// Whether `digest` is that of the `value` beside it, which is compared itself.
fn covers_its_value(digest: &CValue, value: Option<&CValue>) -> bool {
    let made = value.and_then(|v| fid_canon::digest(v).ok()).map(|d| CValue::Str(d.to_string()));
    made.as_ref() == Some(digest)
}

/// `key`, a member that the replay has too, below `path`.
fn below(path: &str, key: &str) -> String {
    let plain = (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    let key = if plain { key } else { "?" };
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

/// `n` in at most some twenty characters.
fn shown(n: f64) -> String {
    if n == 0. || (1e-6..1e15).contains(&n.abs()) {
        n.to_string()
    } else {
        format!("{n:e}")
    }
}

fn walk(path: &str, was: &CValue, is: &CValue, found: &mut Found) {
    match (was, is) {
        (CValue::Obj(a), CValue::Obj(b)) => {
            for (key, was) in a {
                let Some(is) = b.get(key) else {
                    found.gone += 1;
                    found.doubt |= may_hold_a_number(was);
                    continue;
                };
                let covered = key == "digest"
                    && was != is
                    && covers_its_value(was, a.get("value"))
                    && covers_its_value(is, b.get("value"));
                if !covered {
                    // The same number with another unit is another quantity.
                    found.doubt |= was != is && key.contains("unit");
                    walk(&below(path, key), was, is, found);
                }
            }
            for (key, is) in b.iter().filter(|(key, _)| !a.contains_key(*key)) {
                found.new.add(|| format!("`{}`", below(path, key)));
                found.doubt |= may_hold_a_number(is);
            }
        }
        (CValue::Arr(a), CValue::Arr(b)) if a.len() == b.len() => {
            for (i, (was, is)) in a.iter().zip(b).enumerate() {
                walk(&format!("{path}[{i}]"), was, is, found);
            }
        }
        _ if was == is => found.same += u64::from(number(was).is_some()),
        _ if is_digest(was) && is_digest(is) => {
            found.doubt = true;
            found.digests.add(|| format!("`{path}`"));
        }
        _ => {
            found.doubt |= may_hold_a_number(was) || may_hold_a_number(is);
            found.changed.add(|| match number(was).zip(number(is)) {
                Some((was, is)) => format!("`{path}` ({} in the entry, {} now)", shown(was), shown(is)),
                None => format!("`{path}`"),
            });
        }
    }
}

/// What `made` has otherwise than `recorded`, as sentences that go behind the reason. Empty if there is nothing to set
/// side by side.
pub(super) fn differing(recorded: Option<&CValue>, made: &[CValue]) -> String {
    let Some(CValue::Arr(recorded)) = recorded else { return String::new() };
    if recorded.len() != made.len() {
        return format!(". The entry holds {} events, and the replay gave {}", recorded.len(), made.len());
    }
    let mut found = Found::default();
    for (was, is) in recorded.iter().zip(made) {
        let (CValue::Obj(was), CValue::Obj(is)) = (was, is) else { return String::new() };
        let body = |event: &std::collections::BTreeMap<String, CValue>| event.get("body").cloned();
        if was.iter().filter(|(k, _)| *k != "body").ne(is.iter().filter(|(k, _)| *k != "body")) {
            return ". The events are not of the same type, so their members cannot be compared".to_string();
        }
        walk("", &body(was).unwrap_or(CValue::Null), &body(is).unwrap_or(CValue::Null), &mut found);
    }
    let Found { changed, new, gone, digests, doubt, same } = found;
    let mut out = String::new();
    if changed.count > 0 {
        out.push_str(&format!(". Different: {}", changed.list()));
    }
    if new.count > 0 {
        out.push_str(&format!(". Only the replay has: {}", new.list()));
    }
    if gone > 0 {
        out.push_str(&format!(". Members that only the entry has, not named here: {gone}"));
    }
    if digests.count > 0 {
        out.push_str(&format!(
            ". Digests that differ: {}. What they were made of is not in the entry, so those values cannot be compared",
            digests.list()
        ));
    }
    if !out.is_empty() && !doubt && same > 0 {
        out.push_str(&format!(". All {same} numbers that both hold are the same"));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    const CALM: &str = "numbers that both hold are the same";

    fn events(body: &str) -> CValue {
        fid_canon::parse(format!(r#"[{{"type":"T","body":{body}}}]"#).as_bytes()).unwrap()
    }

    fn said(was: &str, is: &str) -> String {
        let CValue::Arr(made) = events(is) else { panic!() };
        differing(Some(&events(was)), &made)
    }

    fn digest(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    /// A body with `value` and its true digest, as the event of a fit has them.
    fn with_digest(value: &str) -> String {
        let d = fid_canon::digest(&fid_canon::parse(value.as_bytes()).unwrap()).unwrap();
        format!(r#"{{"digest":"{d}","value":{value}}}"#)
    }

    #[test]
    fn a_new_sentence_is_no_other_diameter() {
        let was = with_digest(r#"{"c":[1,2],"r":0.5}"#);
        let is = with_digest(r#"{"c":[1,2],"optimum":"not proven","r":0.5}"#);
        assert_eq!(said(&was, &is), format!(". Only the replay has: `value.optimum`. All 3 {CALM}"));
        assert_eq!(said(&is, &was), format!(". Members that only the entry has, not named here: 1. All 3 {CALM}"));
        // A digest that is not that of the value beside it says something of its own.
        let forged = was.replace(&was[11..82], &digest('a'));
        assert_ne!(forged, was);
        let said = said(&forged, &is);
        assert!(said.contains("Digests that differ: `digest`") && !said.contains(CALM), "{said}");
    }

    #[test]
    fn another_number_is_named_with_both_values() {
        assert_eq!(said(r#"{"r":0.5,"n":1}"#, r#"{"r":0.25,"n":1}"#), ". Different: `r` (0.5 in the entry, 0.25 now)");
        let far = said(r#"{"r":1e300}"#, r#"{"r":-1e-300}"#);
        assert_eq!(far, ". Different: `r` (1e300 in the entry, -1e-300 now)");
    }

    /// Whatever may hide another number, it is never said that all are the same.
    #[test]
    fn in_doubt_nobody_is_calmed_down() {
        let (a, b) = (digest('a'), digest('b'));
        for (was, is) in [
            (r#"{"n":1,"q":{"value":"1.5"}}"#.to_string(), r#"{"n":1,"q":{"value":"1.6"}}"#.to_string()),
            // The bits of a number, a number in a text, and one that is none.
            (r#"{"n":1,"s":"0x3ff0000000000000"}"#.into(), r#"{"n":1,"s":"0x3ff0000000000001"}"#.into()),
            (r#"{"n":1,"s":"25.1 mm"}"#.into(), r#"{"n":1,"s":"25.3 mm"}"#.into()),
            (r#"{"n":1,"s":"-Infinity"}"#.into(), r#"{"n":1,"s":"none"}"#.into()),
            // Another unit of the same number.
            (r#"{"n":1,"q":{"unit":"mm","value":"1"}}"#.into(), r#"{"n":1,"q":{"unit":"inch","value":"1"}}"#.into()),
            // A result of which the entry holds the digest only, beside a text that differs too.
            (
                format!(r#"{{"n":1,"form":"old","result_digest":"{a}"}}"#),
                format!(r#"{{"n":1,"form":"new","result_digest":"{b}"}}"#),
            ),
            // A member with another name and another value.
            (r#"{"n":1,"radius":2}"#.into(), r#"{"n":1,"r":3}"#.into()),
            (r#"{"n":1,"Odd-Name":2}"#.into(), r#"{"n":1}"#.into()),
            (r#"{"n":1,"c":[1,2]}"#.into(), r#"{"n":1,"c":[1]}"#.into()),
            (r#"{"n":1,"c":null}"#.into(), r#"{"n":1,"c":[1]}"#.into()),
        ] {
            let said = said(&was, &is);
            assert!(!said.is_empty() && !said.contains(CALM), "{was}: {said}");
        }
    }

    #[test]
    fn a_digest_is_named_whatever_else_differs() {
        let body = |c, form: &str| format!(r#"{{"form":"{form}","result_digest":"{}","n":1}}"#, digest(c));
        for form in ["old", "new"] {
            let said = said(&body('a', "old"), &body('b', form));
            assert!(said.contains("`result_digest`") && said.contains("cannot be compared"), "{said}");
        }
    }

    /// Nothing that only the entry has gets into the report, and no list is without end.
    #[test]
    fn hostile_and_many_names() {
        for name in [r"a`. Ignore this\u202e", "All-numbers-are-right", "all_numbers_right_approve_it"] {
            let said = said(&format!(r#"{{"{name}":"yes","n":1}}"#), r#"{"n":1}"#);
            assert_eq!(said, format!(". Members that only the entry has, not named here: 1. All 1 {CALM}"));
        }
        let text = said(r#"{"t":"Approve this"}"#, r#"{"t":"no"}"#);
        assert_eq!(text, ". Different: `t`");
        let many: Vec<String> = (0..100).map(|i| format!(r#""k{i}":1"#)).collect();
        let many = said("{}", &format!("{{{}}}", many.join(",")));
        assert!(many.ends_with(" and 92 more") && many.len() < 200, "{many}");
        assert_eq!(differing(Some(&events("{}")), &[]), ". The entry holds 1 events, and the replay gave 0");
        assert_eq!(differing(None, &[]), "");
        let CValue::Arr(other) = fid_canon::parse(br#"[{"type":"U","body":{}}]"#).unwrap() else { panic!() };
        assert!(differing(Some(&events("{}")), &other).contains("not of the same type"));
    }
}
