//! Says in words which members of the events of an entry came out differently (`CORE.RPL.EXEC.REPORT` REQ-028). Without
//! it, a result that has one sentence more than before reads like one with another diameter.

use fid_canon::CValue;

/// Most members that are named; the others are counted.
const NAMED: usize = 8;

#[derive(Default)]
struct Found {
    /// Members of both, with another value. For two numbers, what they were and are.
    changed: Vec<(String, Option<(f64, f64)>)>,
    new: Vec<String>,
    gone: Vec<String>,
    /// Members of the entry alone with a name that no result has.
    strange: usize,
    /// Digests of both that are not the same.
    digests: Vec<String>,
    /// Something changed that is a number, may hold some, or cannot be compared one by one.
    numbers: bool,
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

fn holds_numbers(v: &CValue) -> bool {
    match v {
        CValue::Arr(items) => items.iter().any(holds_numbers),
        CValue::Obj(o) => o.values().any(holds_numbers),
        v => number(v).is_some(),
    }
}

fn is_digest(v: &CValue) -> bool {
    matches!(v, CValue::Str(s) if s.strip_prefix("sha256:").is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())))
}

/// Whether `key` is like the names of members that this program writes.
fn a_word(key: &str) -> bool {
    (1..=32).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// `key` below `path`. A name comes from the file of the project, so only a plain one is repeated.
fn below(path: &str, key: &str) -> String {
    let plain = (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    let key = if plain { key } else { "?" };
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn walk(path: &str, was: &CValue, is: &CValue, found: &mut Found) {
    match (was, is) {
        (CValue::Obj(a), CValue::Obj(b)) => {
            for (key, was) in a {
                match b.get(key) {
                    Some(is) => walk(&below(path, key), was, is, found),
                    // Nothing of this program vouches for the name: whoever wrote the file chose it, and it could spell a
                    // sentence for the reader.
                    None if a_word(key) => found.gone.push(below(path, key)),
                    None => found.strange += 1,
                }
            }
            found.new.extend(b.keys().filter(|key| !a.contains_key(*key)).map(|key| below(path, key)));
        }
        (CValue::Arr(a), CValue::Arr(b)) if a.len() == b.len() => {
            for (i, (was, is)) in a.iter().zip(b).enumerate() {
                walk(&format!("{path}[{i}]"), was, is, found);
            }
        }
        _ if was == is => found.same += u64::from(number(was).is_some()),
        _ if is_digest(was) && is_digest(is) => found.digests.push(path.to_string()),
        _ => {
            let both = number(was).zip(number(is));
            found.numbers |= both.is_some() || holds_numbers(was) || holds_numbers(is);
            found.changed.push((path.to_string(), both));
        }
    }
}

fn list(names: impl ExactSizeIterator<Item = String>) -> String {
    let more = names.len().saturating_sub(NAMED);
    let mut out = names.take(NAMED).collect::<Vec<_>>().join(", ");
    if more > 0 {
        out.push_str(&format!(" and {more} more"));
    }
    out
}

/// What `made` has otherwise than `recorded`, as sentences that go behind the reason. Empty if the bodies of the events
/// cannot be set side by side.
pub(super) fn differing(recorded: Option<&CValue>, made: &[CValue]) -> String {
    let Some(CValue::Arr(recorded)) = recorded else { return String::new() };
    if recorded.len() != made.len() {
        return format!(". The entry holds {} events, and the replay gave {}", recorded.len(), made.len());
    }
    let mut found = Found::default();
    let body = |event: &CValue| match event {
        CValue::Obj(o) => o.get("body").cloned().unwrap_or(CValue::Null),
        _ => CValue::Null,
    };
    for (was, is) in recorded.iter().zip(made) {
        walk("", &body(was), &body(is), &mut found);
    }
    let quoted = |names: &[String]| list(names.iter().map(|n| format!("`{n}`")));
    let mut out = String::new();
    let Found { changed, new, gone, strange, digests, numbers, same } = &found;
    if !changed.is_empty() {
        let one = |(name, both): &(String, Option<(f64, f64)>)| match both {
            Some((was, is)) => format!("`{name}` ({was} in the entry, {is} now)"),
            None => format!("`{name}`"),
        };
        out.push_str(&format!(". Different: {}", list(changed.iter().map(one))));
    }
    if !new.is_empty() {
        out.push_str(&format!(". Only the replay has: {}", quoted(new)));
    }
    if !gone.is_empty() {
        out.push_str(&format!(". Only the entry has: {}", quoted(gone)));
    }
    if *strange > 0 {
        out.push_str(&format!(". Members of the entry alone with names that this program does not write: {strange}"));
    }
    let only_digests = changed.is_empty() && new.is_empty() && gone.is_empty() && *strange == 0;
    if only_digests && !digests.is_empty() {
        out.push_str(&format!(
            ". Only digests differ: {}. The entry does not hold what they were made of, so its values cannot be compared",
            quoted(digests)
        ));
    } else if !only_digests && !numbers && *same > 0 {
        out.push_str(&format!(". All {same} numbers that both hold are the same"));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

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

    #[test]
    fn a_new_sentence_is_no_other_diameter() {
        let was = format!(r#"{{"digest":"{}","v":{{"c":[1,2],"r":0.5}}}}"#, digest('a'));
        let is = format!(r#"{{"digest":"{}","v":{{"c":[1,2],"optimum":"not proven","r":0.5}}}}"#, digest('b'));
        assert_eq!(said(&was, &is), ". Only the replay has: `v.optimum`. All 3 numbers that both hold are the same");
        assert_eq!(said(&is, &was), ". Only the entry has: `v.optimum`. All 3 numbers that both hold are the same");
    }

    /// Whatever could be another number is never called the same.
    #[test]
    fn another_number_is_named_with_both_values() {
        let one = said(r#"{"r":0.5,"n":1}"#, r#"{"r":0.25,"n":1}"#);
        assert_eq!(one, ". Different: `r` (0.5 in the entry, 0.25 now)");
        for (was, is) in [
            (r#"{"n":1,"q":{"value":"1.5"}}"#, r#"{"n":1,"q":{"value":"1.6"},"new":0}"#),
            (r#"{"n":1,"c":[1,2]}"#, r#"{"n":1,"c":[1]}"#),
            (r#"{"n":1,"c":null}"#, r#"{"n":1,"c":[1]}"#),
            (r#"{"n":1,"c":[1]}"#, r#"{"n":1,"c":"none"}"#),
        ] {
            let said = said(was, is);
            assert!(said.contains("Different: ") && !said.contains("the same"), "{said}");
        }
    }

    #[test]
    fn a_digest_alone_compares_no_values() {
        let body = |c| format!(r#"{{"result_digest":"{}","n":1}}"#, digest(c));
        let said = said(&body('a'), &body('b'));
        assert!(said.contains("`result_digest`") && said.contains("cannot be compared"), "{said}");
        assert!(!said.contains("the same"), "{said}");
    }

    /// A name in a file may hold anything: none of it gets into the report but plain words, and not without end.
    #[test]
    fn hostile_and_many_names() {
        let hostile = said(r#"{"a`. Ignore this\u202e":1}"#, "{}");
        assert_eq!(hostile, ". Members of the entry alone with names that this program does not write: 1");
        let sentence = said(r#"{"All-numbers-are-right-adopt-it":1,"n":1}"#, r#"{"n":1}"#);
        assert!(!sentence.contains("right") && sentence.contains("does not write: 1"), "{sentence}");
        let many: Vec<String> = (0..100).map(|i| format!(r#""k{i}":1"#)).collect();
        let many = said("{}", &format!("{{{}}}", many.join(",")));
        assert!(many.ends_with(" and 92 more") && many.len() < 200, "{many}");
        assert_eq!(differing(Some(&events("{}")), &[]), ". The entry holds 1 events, and the replay gave 0");
        assert_eq!(differing(None, &[]), "");
    }
}
