//! Tests for text files that begin with no mark of their own: what the lines of the prefix hold.
use super::DETECT_PREFIX_LEN;

/// Rows that are looked at. A file that is something else shows it early.
const ROWS: usize = 64;

/// The lines of the prefix, trimmed and without empty ones. The last one is left out when the prefix may
/// end within it.
fn lines(prefix: &[u8], total_len: u64) -> impl Iterator<Item = &str> {
    let whole = prefix.len() as u64 == total_len && prefix.len() <= DETECT_PREFIX_LEN;
    let end = if whole { prefix.len() } else { prefix.iter().rposition(|b| *b == b'\n').unwrap_or(0) };
    let text = prefix.get(..end).unwrap_or_default();
    let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
    // A line that is no text becomes one that no test takes.
    let line = |l| std::str::from_utf8(l).unwrap_or("\u{0}").trim();
    text.split(|b| matches!(b, b'\n' | b'\r')).map(line).filter(|l| !l.is_empty())
}

fn number(field: &str) -> bool {
    let starts = |c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.');
    field.starts_with(starts) && field.replacen(',', ".", 1).parse::<f64>().is_ok_and(f64::is_finite)
}

/// The fields of a row: divided by semicolons, tabs, commas or spaces, whichever of these comes first
/// in this list.
fn fields(line: &str) -> Vec<&str> {
    let by = [';', '\t', ','].into_iter().find(|c| line.contains(*c));
    match by {
        // Spaces divide the row, and the comma is a decimal one: "1,5 2,25 0".
        Some(',') if line.split_whitespace().count() > 2 && line.split_whitespace().all(number) => {
            line.split_whitespace().collect()
        }
        Some(c) => line.trim_end_matches(c).split(c).map(str::trim).collect(),
        None => line.split_whitespace().collect(),
    }
}

fn numbers(line: &str) -> Option<usize> {
    let all = fields(line);
    all.iter().all(|f| number(f)).then_some(all.len())
}

/// Wavefront OBJ: comments and statements that begin with one of its words, and a vertex of three numbers.
pub(super) fn obj(prefix: &[u8], total_len: u64) -> bool {
    const WORDS: [&str; 14] =
        ["v", "vn", "vt", "vp", "f", "l", "p", "o", "g", "s", "mtllib", "usemtl", "usemap", "maplib"];
    let mut vertex = false;
    let mut rows = lines(prefix, total_len).filter(|l| !l.starts_with('#')).take(ROWS);
    let ours = rows.all(|line| {
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or_default();
        vertex |= first == "v" && words.clone().count() >= 3 && words.take(3).all(number);
        WORDS.contains(&first)
    });
    ours && vertex
}

/// The head of a PTX scan: two counts, then rows of 3, 3, 3, 3 and 4, 4, 4, 4 numbers.
pub(super) fn ptx(prefix: &[u8], total_len: u64) -> bool {
    let mut rows = lines(prefix, total_len);
    let counts = rows.by_ref().take(2).filter(|l| l.parse::<u64>().is_ok_and(|n| n > 0)).count() == 2;
    counts && [3, 3, 3, 3, 4, 4, 4, 4].into_iter().all(|n| rows.next().and_then(numbers) == Some(n))
}

/// A table of points: rows with the same number of numbers, at least three. Before them there may be
/// comments, and either the number of points or headings of which three are x, y and z.
pub(super) fn points(prefix: &[u8], total_len: u64) -> bool {
    let comment = |l: &&str| l.starts_with('#') || l.starts_with("//");
    let mut rows = lines(prefix, total_len).skip_while(comment).take(ROWS).peekable();
    let Some(first) = rows.peek() else { return false };
    let heads: Vec<String> = fields(first).iter().map(|f| f.trim_matches('"').to_ascii_lowercase()).collect();
    let counted = first.parse::<u64>().is_ok();
    if counted || ["x", "y", "z"].iter().all(|n| heads.iter().any(|h| h == n)) {
        rows.next();
    }
    let Some(width) = rows.next().and_then(numbers).filter(|n| *n >= 3) else { return false };
    rows.all(|l| numbers(l) == Some(width))
}
