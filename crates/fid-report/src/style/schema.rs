//! Stable report field names and exact font-size conversion shared by the build and style commands.
pub(crate) const ROLES: [&str; 8] =
    ["title", "heading", "body", "table_header", "table_body", "footnote", "balloon_number", "characteristic_id"];
pub(crate) const OUTCOMES: [&str; 4] = ["CONFORMS", "NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE"];

pub(crate) fn centipoints(t: &str) -> Option<u32> {
    let t = t.strip_suffix("pt")?;
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    if whole.is_empty()
        || whole.len() > 2
        || frac.len() > 2
        || t.ends_with('.')
        || !whole.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let n = format!("{whole}{frac:0<2}").parse::<u32>().ok()?;
    (600..=7200).contains(&n).then_some(n)
}
