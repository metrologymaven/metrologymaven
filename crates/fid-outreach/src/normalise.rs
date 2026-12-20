//! Ordered, versioned masking of non-semantic differences in tutorial output.
use regex::{Captures, Regex};
use std::sync::OnceLock;
struct Rules {
    uuid: Regex,
    timestamp: Regex,
    timing: Regex,
    elapsed: Regex,
    temporary: Regex,
}
fn rules() -> Option<Rules> {
    let t = include_str!("../normalise.toml").parse::<toml::Table>().ok()?;
    if t.get("version")?.as_integer() != Some(1) {
        return None;
    }
    let r = |name: &str| Regex::new(t.get(name)?.as_str()?).ok();
    Some(Rules {
        uuid: r("uuid")?,
        timestamp: r("timestamp")?,
        timing: r("timing")?,
        elapsed: r("elapsed")?,
        temporary: r("temporary")?,
    })
}
pub fn normalise(text: &str) -> String {
    static RULES: OnceLock<Option<Rules>> = OnceLock::new();
    let Some(r) = RULES.get_or_init(rules) else { return text.into() };
    let first = r.uuid.replace_all(text, "<uuid>");
    let second = r.timestamp.replace_all(&first, "<time>");
    let third = r.timing.replace_all(&second, |c: &Captures<'_>| {
        r.elapsed.replace_all(c.get(0).map_or("", |m| m.as_str()), "$1<elapsed>").into_owned()
    });
    r.temporary.replace_all(&third, "<tmp>").into_owned()
}
